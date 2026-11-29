//! Git & GitHub projects domain, local scanner, GitHub CLI enrichment, and repo actions.

pub mod domain;
pub mod scanner;

pub use domain::{
    CiStatus, GitActionResult, GitFilter, GitSnapshot, GitSort, GithubRepoInfo, PrSummary,
    RepoInfo, format_relative_time, parse_github_slug,
};
pub use scanner::{
    discover_roots, enrich_github_info, git_fetch, git_fetch_all, git_init, git_pull,
    scan_local_repos,
};
