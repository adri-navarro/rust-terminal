//! Local Git repository discovery/inspection, GitHub CLI enrichment, and git actions.

use crate::git::domain::{
    CiStatus, GitActionResult, GitSnapshot, GithubRepoInfo, PrSummary, RepoInfo, parse_github_slug,
};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const DEFAULT_ROOT_CANDIDATES: &[&str] = &[
    "StudioProjects",
    "AndroidStudioProjects",
    "IdeaProjects",
    "WebstormProjects",
    "Projects",
    "Developer",
    "Code",
    "GitHub",
    "workspace",
    "Workspace",
    "repos",
    "dev",
    "work",
    "src",
    "git",
];

const PROJECT_MARKERS: &[(&str, &str)] = &[
    ("Cargo.toml", "Rust"),
    ("package.json", "Node.js"),
    ("build.gradle.kts", "Gradle / Kotlin"),
    ("build.gradle", "Gradle"),
    ("settings.gradle.kts", "Gradle / Kotlin"),
    ("settings.gradle", "Gradle"),
    ("pom.xml", "Maven"),
    ("pubspec.yaml", "Flutter / Dart"),
    ("composer.json", "PHP / Composer"),
    ("pyproject.toml", "Python"),
    ("requirements.txt", "Python"),
    ("go.mod", "Go"),
    ("Gemfile", "Ruby"),
    ("Package.swift", "Swift"),
    ("CMakeLists.txt", "C/C++"),
    ("Makefile", "Make"),
    ("docker-compose.yml", "Docker"),
    ("docker-compose.yaml", "Docker"),
    ("compose.yml", "Docker"),
    ("compose.yaml", "Docker"),
    (".idea", "IDE"),
    (".vscode", "VS Code"),
];

const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    ".cargo",
    ".rustup",
    ".cache",
    "Library",
    "__pycache__",
    ".venv",
    "venv",
];

fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    } else if trimmed == "~" {
        if let Some(home) = dirs::home_dir() {
            return home;
        }
    }
    PathBuf::from(trimmed)
}

fn resolve_binary(name: &str, fallbacks: &[&str]) -> String {
    for path in fallbacks {
        if Path::new(path).is_file() {
            return (*path).to_string();
        }
    }
    name.to_string()
}

fn git_bin() -> String {
    resolve_binary(
        "git",
        &[
            "/opt/homebrew/bin/git",
            "/usr/local/bin/git",
            "/Library/Developer/CommandLineTools/usr/bin/git",
            "/usr/bin/git",
        ],
    )
}

fn gh_bin() -> Option<String> {
    for path in &[
        "/opt/homebrew/bin/gh",
        "/usr/local/bin/gh",
        "/usr/bin/gh",
    ] {
        if Path::new(path).is_file() {
            return Some((*path).to_string());
        }
    }
    if Command::new("gh")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
    {
        return Some("gh".to_string());
    }
    None
}

/// Resolve the directories to scan for Git repositories.
pub fn discover_roots(configured: &[String]) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let mut seen = HashSet::new();

    if !configured.is_empty() {
        for raw in configured {
            let p = expand_tilde(raw);
            if p.is_dir() {
                let canon = fs::canonicalize(&p).unwrap_or(p);
                if seen.insert(canon.clone()) {
                    roots.push(canon);
                }
            }
        }
        return roots;
    }

    if let Some(home) = dirs::home_dir() {
        for candidate in DEFAULT_ROOT_CANDIDATES {
            let p = home.join(candidate);
            if p.is_dir() {
                let canon = fs::canonicalize(&p).unwrap_or(p);
                if seen.insert(canon.clone()) {
                    roots.push(canon);
                }
            }
        }
        // Also auto-discover top-level directories in $HOME with "project" or "repo" in their name
        // (e.g. personal-projects, laravel-projects, projects-to-review).
        if let Ok(entries) = fs::read_dir(&home) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
                    continue;
                };
                if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
                    continue;
                }
                let lower = name.to_ascii_lowercase();
                if lower.contains("project") || lower.contains("repo") {
                    let canon = fs::canonicalize(&path).unwrap_or(path);
                    if seen.insert(canon.clone()) {
                        roots.push(canon);
                    }
                }
            }
        }
    }

    roots
}

fn detect_project_kind(dir: &Path) -> Option<&'static str> {
    for &(marker, label) in PROJECT_MARKERS {
        if dir.join(marker).exists() {
            return Some(label);
        }
    }
    None
}

fn dir_mtime_epoch(dir: &Path) -> i64 {
    fs::metadata(dir)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn collect_repos_in_dir(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    out: &mut Vec<(PathBuf, bool)>,
    seen: &mut HashSet<PathBuf>,
) {
    if dir.join(".git").exists() {
        let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if seen.insert(canon.clone()) {
            out.push((canon, true));
        }
        return;
    }
    if depth > 0 && detect_project_kind(dir).is_some() {
        let canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        if seen.insert(canon.clone()) {
            out.push((canon, false));
        }
        return;
    }
    if depth >= max_depth {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(|s| s.to_string()) else {
            continue;
        };
        if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        collect_repos_in_dir(&path, depth + 1, max_depth, out, seen);
    }
}

fn find_git_toplevel(git: &str, dir: &Path) -> Option<PathBuf> {
    let out = Command::new(git)
        .args(["-C", &dir.to_string_lossy(), "rev-parse", "--show-toplevel"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        return None;
    }
    let p = PathBuf::from(s);
    Some(fs::canonicalize(&p).unwrap_or(p))
}

fn inspect_repo(git: &str, path: &Path) -> Option<RepoInfo> {
    let path_str = path.to_string_lossy().to_string();
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("repo")
        .to_string();

    let status_out = Command::new(git)
        .args(["-C", &path_str, "status", "--porcelain=v2", "--branch"])
        .output()
        .ok()?;
    if !status_out.status.success() {
        return None;
    }

    let mut branch = "HEAD".to_string();
    let mut detached = false;
    let mut staged = 0usize;
    let mut modified = 0usize;
    let mut untracked = 0usize;
    let mut ahead = 0usize;
    let mut behind = 0usize;

    for line in String::from_utf8_lossy(&status_out.stdout).lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            if head == "(detached)" {
                detached = true;
                branch = "detached".to_string();
            } else {
                branch = head.to_string();
            }
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            for part in ab.split_whitespace() {
                if let Some(a) = part.strip_prefix('+') {
                    ahead = a.parse().unwrap_or(0);
                } else if let Some(b) = part.strip_prefix('-') {
                    behind = b.parse().unwrap_or(0);
                }
            }
        } else if line.starts_with("1 ") || line.starts_with("2 ") {
            // Porcelain v2: "1 XY ..." or "2 XY ..."
            let bytes = line.as_bytes();
            if bytes.len() >= 4 {
                let x = bytes[2];
                let y = bytes[3];
                if x != b'.' {
                    staged += 1;
                }
                if y != b'.' {
                    modified += 1;
                }
            }
        } else if line.starts_with("u ") {
            // Unmerged conflict
            modified += 1;
        } else if line.starts_with("? ") {
            untracked += 1;
        }
    }

    let (last_commit_epoch, last_commit_hash, last_commit_subject) = Command::new(git)
        .args(["-C", &path_str, "log", "-1", "--format=%ct\x1f%h\x1f%s"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            let mut parts = s.trim_end_matches(['\r', '\n']).splitn(3, '\x1f');
            let epoch = parts.next().and_then(|v| v.parse::<i64>().ok()).unwrap_or(0);
            let hash = parts.next().unwrap_or("").to_string();
            let subj = parts.next().unwrap_or("").to_string();
            (epoch, hash, subj)
        })
        .unwrap_or((0, String::new(), String::new()));

    if detached && !last_commit_hash.is_empty() {
        branch = format!("@{last_commit_hash}");
    }

    let stash_count = Command::new(git)
        .args(["-C", &path_str, "stash", "list"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.trim().is_empty())
                .count()
        })
        .unwrap_or(0);

    let remote_url = Command::new(git)
        .args(["-C", &path_str, "remote", "get-url", "origin"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty());

    let github_slug = remote_url.as_deref().and_then(parse_github_slug);

    Some(RepoInfo {
        name,
        path: path.to_path_buf(),
        has_git: true,
        branch,
        detached,
        staged,
        modified,
        untracked,
        ahead,
        behind,
        stash_count,
        last_commit_epoch,
        last_commit_hash,
        last_commit_subject,
        remote_url,
        github_slug,
        github: None,
    })
}

fn inspect_non_git_project(path: &Path) -> RepoInfo {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project")
        .to_string();
    let kind = detect_project_kind(path).unwrap_or("Local");
    RepoInfo {
        name,
        path: path.to_path_buf(),
        has_git: false,
        branch: "no git".to_string(),
        detached: false,
        staged: 0,
        modified: 0,
        untracked: 0,
        ahead: 0,
        behind: 0,
        stash_count: 0,
        last_commit_epoch: dir_mtime_epoch(path),
        last_commit_hash: String::new(),
        last_commit_subject: format!("{kind} project · not initialized with git"),
        remote_url: None,
        github_slug: None,
        github: None,
    }
}

/// Scan all discovered roots (plus active terminal tab CWDs) in parallel.
pub fn scan_local_repos(
    configured_roots: &[String],
    extra_cwds: &[PathBuf],
    previous_github: &HashMap<String, GithubRepoInfo>,
) -> GitSnapshot {
    let git = git_bin();
    let roots = discover_roots(configured_roots);
    let mut repo_paths = Vec::new();
    let mut seen = HashSet::new();

    for root in &roots {
        collect_repos_in_dir(root, 0, 2, &mut repo_paths, &mut seen);
    }
    for cwd in extra_cwds {
        if let Some(top) = find_git_toplevel(&git, cwd) {
            if seen.insert(top.clone()) {
                repo_paths.push((top, true));
            }
        }
    }

    let worker_count = repo_paths.len().clamp(1, 8);
    let queue = Arc::new(Mutex::new(repo_paths));
    let results: Arc<Mutex<Vec<RepoInfo>>> = Arc::new(Mutex::new(Vec::new()));

    std::thread::scope(|s| {
        for _ in 0..worker_count {
            let queue = Arc::clone(&queue);
            let results = Arc::clone(&results);
            let git_ref = git.as_str();
            s.spawn(move || loop {
                let next = queue.lock().ok().and_then(|mut q| q.pop());
                let Some((path, is_git)) = next else { break };
                let info_opt = if is_git {
                    inspect_repo(git_ref, &path)
                } else {
                    Some(inspect_non_git_project(&path))
                };
                if let Some(mut info) = info_opt {
                    if let Some(ref slug) = info.github_slug {
                        if let Some(cached) = previous_github.get(slug) {
                            info.github = Some(cached.clone());
                        }
                    }
                    if let Ok(mut out) = results.lock() {
                        out.push(info);
                    }
                }
            });
        }
    });

    let mut repos = results.lock().map(|r| r.clone()).unwrap_or_default();
    repos.sort_by(|a, b| {
        b.last_commit_epoch
            .cmp(&a.last_commit_epoch)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });

    let gh_path = gh_bin();
    let gh_available = gh_path.is_some();

    GitSnapshot {
        repos,
        roots,
        gh_available,
        gh_authenticated: false,
        gh_loading: gh_available,
        scanned_at_epoch: now_epoch(),
    }
}

fn fetch_github_for_slug(gh: &str, slug: &str) -> Option<GithubRepoInfo> {
    // 1) Open pull requests via Go template (tab-delimited, zero JSON deps)
    let pr_tmpl = "{{range .}}{{.number}}\t{{.isDraft}}\t{{.reviewDecision}}\t{{.headRefName}}\t{{.url}}\t{{.title}}\n{{end}}";
    let pr_out = Command::new(gh)
        .args([
            "pr",
            "list",
            "--repo",
            slug,
            "--state",
            "open",
            "--limit",
            "8",
            "--json",
            "number,isDraft,reviewDecision,headRefName,url,title",
            "--template",
            pr_tmpl,
        ])
        .output()
        .ok()?;

    let mut open_prs = Vec::new();
    if pr_out.status.success() {
        for line in String::from_utf8_lossy(&pr_out.stdout).lines() {
            let parts: Vec<&str> = line.splitn(6, '\t').collect();
            if parts.len() < 6 {
                continue;
            }
            let Ok(number) = parts[0].trim().parse::<u64>() else {
                continue;
            };
            let is_draft = parts[1].trim() == "true";
            let review = parts[2].trim();
            let review_decision = if review.is_empty() || review == "<no value>" {
                None
            } else {
                Some(review.to_string())
            };
            let head_branch = parts[3].trim().to_string();
            let url = parts[4].trim().to_string();
            let title = parts[5].trim().to_string();
            open_prs.push(PrSummary {
                number,
                title,
                url,
                is_draft,
                review_decision,
                head_branch,
            });
        }
    }

    // 2) Latest workflow run status
    let run_tmpl = "{{range .}}{{.status}}\t{{.conclusion}}\t{{.url}}\t{{.name}}\n{{end}}";
    let run_out = Command::new(gh)
        .args([
            "run",
            "list",
            "--repo",
            slug,
            "--limit",
            "1",
            "--json",
            "status,conclusion,url,name",
            "--template",
            run_tmpl,
        ])
        .output()
        .ok();

    let mut ci_status = CiStatus::Unknown;
    let mut ci_workflow = None;
    let mut ci_url = None;

    if let Some(out) = run_out.filter(|o| o.status.success()) {
        if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
            let parts: Vec<&str> = line.splitn(4, '\t').collect();
            if parts.len() >= 4 {
                let status = parts[0].trim().to_ascii_lowercase();
                let conclusion = parts[1].trim().to_ascii_lowercase();
                ci_status = if status == "in_progress" || status == "queued" || status == "waiting" {
                    CiStatus::Pending
                } else {
                    match conclusion.as_str() {
                        "success" | "neutral" | "skipped" => CiStatus::Success,
                        "failure" | "timed_out" | "action_required" => CiStatus::Failure,
                        "cancelled" => CiStatus::Unknown,
                        _ if !status.is_empty() => CiStatus::Pending,
                        _ => CiStatus::Unknown,
                    }
                };
                let url = parts[2].trim();
                if !url.is_empty() {
                    ci_url = Some(url.to_string());
                }
                let wf = parts[3].trim();
                if !wf.is_empty() {
                    ci_workflow = Some(wf.to_string());
                }
            }
        }
    }

    Some(GithubRepoInfo {
        slug: slug.to_string(),
        web_url: format!("https://github.com/{slug}"),
        open_prs,
        ci_status,
        ci_workflow,
        ci_url,
    })
}

/// Enrich a list of unique GitHub `owner/repo` slugs using the `gh` CLI.
/// Returns `(gh_available, gh_authenticated, slug -> GithubRepoInfo)`.
pub fn enrich_github_info(slugs: Vec<String>) -> (bool, bool, HashMap<String, GithubRepoInfo>) {
    let Some(gh) = gh_bin() else {
        return (false, false, HashMap::new());
    };

    let authed = Command::new(&gh)
        .args(["auth", "status"])
        .output()
        .is_ok_and(|o| o.status.success());

    if !authed || slugs.is_empty() {
        return (true, authed, HashMap::new());
    }

    let mut unique = Vec::new();
    let mut seen = HashSet::new();
    for slug in slugs {
        if seen.insert(slug.clone()) {
            unique.push(slug);
        }
    }

    let worker_count = unique.len().clamp(1, 4);
    let queue = Arc::new(Mutex::new(unique));
    let out = Arc::new(Mutex::new(HashMap::new()));

    std::thread::scope(|s| {
        for _ in 0..worker_count {
            let queue = Arc::clone(&queue);
            let out = Arc::clone(&out);
            let gh_ref = gh.as_str();
            s.spawn(move || loop {
                let next = queue.lock().ok().and_then(|mut q| q.pop());
                let Some(slug) = next else { break };
                if let Some(info) = fetch_github_for_slug(gh_ref, &slug) {
                    if let Ok(mut map) = out.lock() {
                        map.insert(slug, info);
                    }
                }
            });
        }
    });

    let map = out.lock().map(|m| m.clone()).unwrap_or_default();
    (true, true, map)
}

pub fn git_init(path: &Path) -> GitActionResult {
    let git = git_bin();
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("project");
    match Command::new(&git)
        .args(["-C", &path.to_string_lossy(), "init"])
        .output()
    {
        Ok(o) if o.status.success() => GitActionResult {
            repo_path: Some(path.to_path_buf()),
            action: "init".to_string(),
            ok: true,
            message: format!("Initialized git repository in {name}"),
        },
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr)
                .lines()
                .next()
                .unwrap_or("git init failed")
                .trim()
                .to_string();
            GitActionResult {
                repo_path: Some(path.to_path_buf()),
                action: "init".to_string(),
                ok: false,
                message: format!("git init {name} failed: {err}"),
            }
        }
        Err(e) => GitActionResult {
            repo_path: Some(path.to_path_buf()),
            action: "init".to_string(),
            ok: false,
            message: format!("git init {name} failed: {e}"),
        },
    }
}

pub fn git_fetch(path: &Path) -> GitActionResult {
    let git = git_bin();
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("repo");
    match Command::new(&git)
        .args(["-C", &path.to_string_lossy(), "fetch", "--prune"])
        .output()
    {
        Ok(o) if o.status.success() => GitActionResult {
            repo_path: Some(path.to_path_buf()),
            action: "fetch".to_string(),
            ok: true,
            message: format!("Fetched {name}"),
        },
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr)
                .lines()
                .next()
                .unwrap_or("fetch failed")
                .trim()
                .to_string();
            GitActionResult {
                repo_path: Some(path.to_path_buf()),
                action: "fetch".to_string(),
                ok: false,
                message: format!("Fetch {name} failed: {err}"),
            }
        }
        Err(e) => GitActionResult {
            repo_path: Some(path.to_path_buf()),
            action: "fetch".to_string(),
            ok: false,
            message: format!("Fetch {name} failed: {e}"),
        },
    }
}

pub fn git_pull(path: &Path) -> GitActionResult {
    let git = git_bin();
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("repo");
    match Command::new(&git)
        .args(["-C", &path.to_string_lossy(), "pull", "--ff-only"])
        .output()
    {
        Ok(o) if o.status.success() => {
            let first = String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .unwrap_or("up to date")
                .trim()
                .to_string();
            GitActionResult {
                repo_path: Some(path.to_path_buf()),
                action: "pull".to_string(),
                ok: true,
                message: format!("Pull {name}: {first}"),
            }
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr)
                .lines()
                .next()
                .unwrap_or("pull failed")
                .trim()
                .to_string();
            GitActionResult {
                repo_path: Some(path.to_path_buf()),
                action: "pull".to_string(),
                ok: false,
                message: format!("Pull {name} failed: {err}"),
            }
        }
        Err(e) => GitActionResult {
            repo_path: Some(path.to_path_buf()),
            action: "pull".to_string(),
            ok: false,
            message: format!("Pull {name} failed: {e}"),
        },
    }
}

pub fn git_fetch_all(paths: &[PathBuf]) -> GitActionResult {
    if paths.is_empty() {
        return GitActionResult {
            repo_path: None,
            action: "fetch-all".to_string(),
            ok: true,
            message: "No repositories to fetch".to_string(),
        };
    }
    let worker_count = paths.len().clamp(1, 6);
    let queue = Arc::new(Mutex::new(paths.to_vec()));
    let ok_count = Arc::new(Mutex::new(0usize));
    let fail_count = Arc::new(Mutex::new(0usize));

    std::thread::scope(|s| {
        for _ in 0..worker_count {
            let queue = Arc::clone(&queue);
            let ok_count = Arc::clone(&ok_count);
            let fail_count = Arc::clone(&fail_count);
            s.spawn(move || loop {
                let next = queue.lock().ok().and_then(|mut q| q.pop());
                let Some(path) = next else { break };
                let res = git_fetch(&path);
                if res.ok {
                    if let Ok(mut c) = ok_count.lock() {
                        *c += 1;
                    }
                } else if let Ok(mut c) = fail_count.lock() {
                    *c += 1;
                }
            });
        }
    });

    let ok = ok_count.lock().map(|c| *c).unwrap_or(0);
    let fail = fail_count.lock().map(|c| *c).unwrap_or(0);
    if fail == 0 {
        GitActionResult {
            repo_path: None,
            action: "fetch-all".to_string(),
            ok: true,
            message: format!("Fetched all {ok} repos"),
        }
    } else {
        GitActionResult {
            repo_path: None,
            action: "fetch-all".to_string(),
            ok: false,
            message: format!("Fetched {ok} repos ({fail} failed)"),
        }
    }
}
