//! Pure domain model for the Git & GitHub Projects view.
//!
//! Contains zero filesystem, subprocess, or UI dependencies.

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitFilter {
    All,
    Dirty,
    Unpushed,
    PullRequests,
    NoGit,
}

impl GitFilter {
    pub const ALL: &'static [GitFilter] = &[
        GitFilter::All,
        GitFilter::Dirty,
        GitFilter::Unpushed,
        GitFilter::PullRequests,
        GitFilter::NoGit,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GitFilter::All => "All",
            GitFilter::Dirty => "Dirty",
            GitFilter::Unpushed => "Unpushed",
            GitFilter::PullRequests => "PRs",
            GitFilter::NoGit => "No Git",
        }
    }

    pub fn next(self) -> Self {
        match self {
            GitFilter::All => GitFilter::Dirty,
            GitFilter::Dirty => GitFilter::Unpushed,
            GitFilter::Unpushed => GitFilter::PullRequests,
            GitFilter::PullRequests => GitFilter::NoGit,
            GitFilter::NoGit => GitFilter::All,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitSort {
    Recent,
    DirtyFirst,
    Name,
}

impl GitSort {
    pub const ALL: &'static [GitSort] = &[GitSort::Recent, GitSort::DirtyFirst, GitSort::Name];

    pub fn label(self) -> &'static str {
        match self {
            GitSort::Recent => "Recent",
            GitSort::DirtyFirst => "Dirty",
            GitSort::Name => "Name",
        }
    }

    pub fn next(self) -> Self {
        match self {
            GitSort::Recent => GitSort::DirtyFirst,
            GitSort::DirtyFirst => GitSort::Name,
            GitSort::Name => GitSort::Recent,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiStatus {
    Success,
    Failure,
    Pending,
    Unknown,
}

impl CiStatus {
    pub fn label(self) -> &'static str {
        match self {
            CiStatus::Success => "Passing",
            CiStatus::Failure => "Failing",
            CiStatus::Pending => "Running",
            CiStatus::Unknown => "No CI",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PrSummary {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub is_draft: bool,
    pub review_decision: Option<String>,
    pub head_branch: String,
}

#[derive(Debug, Clone)]
pub struct GithubRepoInfo {
    pub slug: String,
    pub web_url: String,
    pub open_prs: Vec<PrSummary>,
    pub ci_status: CiStatus,
    pub ci_workflow: Option<String>,
    pub ci_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RepoInfo {
    pub name: String,
    pub path: PathBuf,
    pub has_git: bool,
    pub branch: String,
    pub detached: bool,
    pub staged: usize,
    pub modified: usize,
    pub untracked: usize,
    pub ahead: usize,
    pub behind: usize,
    pub stash_count: usize,
    pub last_commit_epoch: i64,
    pub last_commit_hash: String,
    pub last_commit_subject: String,
    pub remote_url: Option<String>,
    pub github_slug: Option<String>,
    pub github: Option<GithubRepoInfo>,
}

impl RepoInfo {
    pub fn is_dirty(&self) -> bool {
        self.staged > 0 || self.modified > 0 || self.untracked > 0
    }

    pub fn total_changes(&self) -> usize {
        self.staged + self.modified + self.untracked
    }

    pub fn has_unpushed(&self) -> bool {
        self.ahead > 0
    }

    pub fn open_pr_count(&self) -> usize {
        self.github.as_ref().map_or(0, |g| g.open_prs.len())
    }

    pub fn github_web_url(&self) -> Option<String> {
        if let Some(ref gh) = self.github {
            return Some(gh.web_url.clone());
        }
        self.github_slug
            .as_ref()
            .map(|slug| format!("https://github.com/{slug}"))
    }
}

#[derive(Debug, Clone)]
pub struct GitSnapshot {
    pub repos: Vec<RepoInfo>,
    pub roots: Vec<PathBuf>,
    pub gh_available: bool,
    pub gh_authenticated: bool,
    pub gh_loading: bool,
    pub scanned_at_epoch: i64,
}

impl GitSnapshot {
    pub fn dirty_count(&self) -> usize {
        self.repos.iter().filter(|r| r.is_dirty()).count()
    }

    pub fn unpushed_count(&self) -> usize {
        self.repos.iter().filter(|r| r.has_unpushed()).count()
    }

    pub fn total_open_prs(&self) -> usize {
        self.repos.iter().map(|r| r.open_pr_count()).sum()
    }

    pub fn filter_and_sort(
        &self,
        query: &str,
        filter: GitFilter,
        sort: GitSort,
    ) -> Vec<usize> {
        let q = query.trim().to_ascii_lowercase();
        let mut indices: Vec<usize> = self
            .repos
            .iter()
            .enumerate()
            .filter(|(_, r)| match filter {
                GitFilter::All => true,
                GitFilter::Dirty => r.is_dirty(),
                GitFilter::Unpushed => r.has_unpushed(),
                GitFilter::PullRequests => r.open_pr_count() > 0,
                GitFilter::NoGit => !r.has_git,
            })
            .filter(|(_, r)| {
                if q.is_empty() {
                    return true;
                }
                r.name.to_ascii_lowercase().contains(&q)
                    || r.branch.to_ascii_lowercase().contains(&q)
                    || r.github_slug
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&q))
                    || r.last_commit_subject.to_ascii_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect();

        indices.sort_by(|&a, &b| {
            let ra = &self.repos[a];
            let rb = &self.repos[b];
            match sort {
                GitSort::Recent => rb
                    .last_commit_epoch
                    .cmp(&ra.last_commit_epoch)
                    .then_with(|| ra.name.to_ascii_lowercase().cmp(&rb.name.to_ascii_lowercase())),
                GitSort::DirtyFirst => rb
                    .is_dirty()
                    .cmp(&ra.is_dirty())
                    .then_with(|| rb.total_changes().cmp(&ra.total_changes()))
                    .then_with(|| rb.ahead.cmp(&ra.ahead))
                    .then_with(|| rb.last_commit_epoch.cmp(&ra.last_commit_epoch)),
                GitSort::Name => ra.name.to_ascii_lowercase().cmp(&rb.name.to_ascii_lowercase()),
            }
        });
        indices
    }
}

#[derive(Debug, Clone)]
pub struct GitActionResult {
    pub repo_path: Option<PathBuf>,
    pub action: String,
    pub ok: bool,
    pub message: String,
}

/// Extract `owner/repo` from a GitHub HTTPS or SSH remote URL.
pub fn parse_github_slug(remote_url: &str) -> Option<String> {
    let url = remote_url.trim();
    let rest = if let Some(s) = url.strip_prefix("git@github.com:") {
        s
    } else if let Some(s) = url.strip_prefix("ssh://git@github.com/") {
        s
    } else if let Some(s) = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
    {
        s
    } else {
        return None;
    };
    let clean = rest
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let mut parts = clean.split('/');
    let owner = parts.next()?.trim();
    let repo = parts.next()?.trim();
    if owner.is_empty() || repo.is_empty() || parts.next().is_some() {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

/// Human-friendly relative timestamp (e.g. `2m ago`, `5h ago`, `3d ago`).
pub fn format_relative_time(epoch: i64, now_epoch: i64) -> String {
    if epoch <= 0 {
        return "no commits".to_string();
    }
    let diff = (now_epoch - epoch).max(0);
    if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3600)
    } else if diff < 86_400 * 30 {
        format!("{}d ago", diff / 86_400)
    } else if diff < 86_400 * 365 {
        format!("{}mo ago", diff / (86_400 * 30))
    } else {
        format!("{}y ago", diff / (86_400 * 365))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_repo(name: &str, branch: &str, modified: usize, ahead: usize, epoch: i64, prs: usize) -> RepoInfo {
        let github = if prs > 0 {
            Some(GithubRepoInfo {
                slug: format!("adri/{name}"),
                web_url: format!("https://github.com/adri/{name}"),
                open_prs: (0..prs)
                    .map(|i| PrSummary {
                        number: i as u64 + 1,
                        title: format!("PR {i}"),
                        url: format!("https://github.com/adri/{name}/pull/{}", i + 1),
                        is_draft: false,
                        review_decision: None,
                        head_branch: branch.to_string(),
                    })
                    .collect(),
                ci_status: CiStatus::Success,
                ci_workflow: Some("CI".to_string()),
                ci_url: None,
            })
        } else {
            None
        };
        RepoInfo {
            name: name.to_string(),
            path: PathBuf::from(format!("/tmp/{name}")),
            has_git: true,
            branch: branch.to_string(),
            detached: false,
            staged: 0,
            modified,
            untracked: 0,
            ahead,
            behind: 0,
            stash_count: 0,
            last_commit_epoch: epoch,
            last_commit_hash: "abc1234".to_string(),
            last_commit_subject: "init".to_string(),
            remote_url: None,
            github_slug: Some(format!("adri/{name}")),
            github,
        }
    }

    #[test]
    fn parses_github_ssh_and_https_urls() {
        assert_eq!(
            parse_github_slug("git@github.com:adri-navarro/rust-terminal.git").as_deref(),
            Some("adri-navarro/rust-terminal")
        );
        assert_eq!(
            parse_github_slug("https://github.com/adri-navarro/rust-terminal.git").as_deref(),
            Some("adri-navarro/rust-terminal")
        );
        assert_eq!(
            parse_github_slug("https://github.com/adri-navarro/rust-terminal/").as_deref(),
            Some("adri-navarro/rust-terminal")
        );
        assert_eq!(
            parse_github_slug("ssh://git@github.com/org/repo.git").as_deref(),
            Some("org/repo")
        );
        assert_eq!(parse_github_slug("https://gitlab.com/org/repo.git"), None);
    }

    #[test]
    fn filters_and_sorts_repos() {
        let mut plain = sample_repo("fixyourelbow", "no git", 0, 0, 1500, 0);
        plain.has_git = false;
        let snap = GitSnapshot {
            repos: vec![
                sample_repo("zeta", "main", 0, 0, 1000, 0),
                sample_repo("alpha", "feat/ui", 3, 1, 500, 2),
                sample_repo("beta", "dev", 0, 2, 2000, 0),
                plain,
            ],
            roots: Vec::new(),
            gh_available: true,
            gh_authenticated: true,
            gh_loading: false,
            scanned_at_epoch: 3000,
        };

        let by_recent = snap.filter_and_sort("", GitFilter::All, GitSort::Recent);
        assert_eq!(by_recent, vec![2, 3, 0, 1]);

        let dirty_only = snap.filter_and_sort("", GitFilter::Dirty, GitSort::Name);
        assert_eq!(dirty_only, vec![1]);

        let unpushed = snap.filter_and_sort("", GitFilter::Unpushed, GitSort::Name);
        assert_eq!(unpushed, vec![1, 2]);

        let prs = snap.filter_and_sort("", GitFilter::PullRequests, GitSort::Name);
        assert_eq!(prs, vec![1]);

        let no_git = snap.filter_and_sort("", GitFilter::NoGit, GitSort::Name);
        assert_eq!(no_git, vec![3]);

        let by_branch = snap.filter_and_sort("feat/ui", GitFilter::All, GitSort::Name);
        assert_eq!(by_branch, vec![1]);
    }

    #[test]
    fn formats_relative_times() {
        let now = 1_000_000;
        assert_eq!(format_relative_time(0, now), "no commits");
        assert_eq!(format_relative_time(now - 20, now), "just now");
        assert_eq!(format_relative_time(now - 300, now), "5m ago");
        assert_eq!(format_relative_time(now - 7200, now), "2h ago");
        assert_eq!(format_relative_time(now - 86_400 * 4, now), "4d ago");
    }
}
