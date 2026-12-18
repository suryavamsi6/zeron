//! A local-only, two-step publisher. GitHub REST creates the PR; it cannot push a branch.
use super::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

const LEASE: Duration = Duration::from_secs(120);
const STATUS_LIFETIME: Duration = Duration::from_secs(600);
const STATUS_INTERVAL: Duration = Duration::from_secs(2);
const INCONCLUSIVE: &str =
    "GitHub did not confirm creation. Check Pull requests on GitHub before trying again.";
const CHECKOUT_CHANGED: &str = "The checkout or GitHub branch changed. Review it again.";

#[derive(Clone, Default)]
pub(crate) struct CreateChangeRequests {
    pending: Arc<std::sync::Mutex<BTreeMap<String, Confirmation>>>,
    status: Arc<std::sync::Mutex<BTreeMap<String, StatusReceipt>>>,
    // Serialize posts, and never try another post for an ambiguous same target in this engine.
    submitted: Arc<tokio::sync::Mutex<BTreeSet<(String, String, String)>>>,
}

struct Confirmation {
    token: String,
    expires: Instant,
    candidate: Candidate,
}

#[derive(Clone)]
struct StatusReceipt {
    token: String,
    expires: Instant,
    last_read: Option<Instant>,
    candidate: Candidate,
    number: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct Candidate {
    checkout: PathBuf,
    repo: String,
    head: String,
    base: String,
    head_oid: String,
    base_oid: String,
    actor: String,
    title: String,
}

enum Inspection {
    Candidate(Candidate, Comparison),
    Existing(Candidate, u64, String),
}

struct Comparison {
    ahead: u64,
    commits: Vec<Value>,
}

pub(crate) fn unavailable(reason: &str) -> Value {
    json!({"state":"unavailable", "reason":reason})
}

impl CreateChangeRequests {
    fn published(
        &self,
        session: &str,
        state: &str,
        candidate: Candidate,
        number: u64,
        url: String,
    ) -> Value {
        let mut reply = json!({"state":state, "url":url, "number":number, "repo":candidate.repo,
            "head":candidate.head, "base":candidate.base,
            "title":(!candidate.title.is_empty()).then_some(&candidate.title)});
        // An existing PR may have advanced beyond this local checkout. Its URL is still real,
        // but do not grant reads for an unverified revision or label it as this worktree's PR.
        if !oid(&candidate.base_oid) {
            return reply;
        }
        if let Ok(mut receipts) = self.status.lock() {
            let now = Instant::now();
            receipts.retain(|_, r| r.expires > now);
            if receipts.len() < 32 || receipts.contains_key(session) {
                let token = uuid::Uuid::new_v4().to_string();
                reply["receipt"] = json!(token);
                receipts.insert(
                    session.into(),
                    StatusReceipt {
                        token,
                        expires: now + STATUS_LIFETIME,
                        last_read: None,
                        candidate,
                        number,
                    },
                );
            }
        }
        reply
    }

    pub(crate) async fn read_status<F, Fut>(
        &self,
        github: &GitHubCli,
        session: &str,
        receipt: &str,
        root: F,
    ) -> Value
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Option<PathBuf>>,
    {
        let valid = self.status.lock().ok().and_then(|mut receipts| {
            let saved = receipts.get_mut(session)?;
            let now = Instant::now();
            if saved.token != receipt
                || saved.expires <= now
                || saved
                    .last_read
                    .is_some_and(|last| now.duration_since(last) < STATUS_INTERVAL)
            {
                return None;
            }
            saved.last_read = Some(now);
            Some(saved.clone())
        });
        let Some(receipt) = valid else {
            return unavailable(
                "Wait a moment or reopen the pull request preview to refresh its status.",
            );
        };
        let candidate = &receipt.candidate;
        if root().await.as_deref() != Some(candidate.checkout.as_path())
            || !same_local_head(github, candidate).await
        {
            return unavailable(CHECKOUT_CHANGED);
        }
        let pr = match get(
            github,
            format!("repos/{}/pulls/{}", candidate.repo, receipt.number),
        )
        .await
        {
            Ok(pr) => pr,
            Err(reason) => return unavailable(&reason),
        };
        let Some((number, url)) =
            matching_pr(&pr, candidate).filter(|(number, _)| *number == receipt.number)
        else {
            return unavailable(CHECKOUT_CHANGED);
        };
        let remote_base = pr["base"]["sha"].as_str().filter(|sha| oid(sha));
        let merged = pr["state"] == "closed"
            && pr["merged"] == true
            && pr["merged_at"]
                .as_str()
                .is_some_and(|time| DateTime::parse_from_rfc3339(time).is_ok());
        if pr["head"]["sha"] != candidate.head_oid
            || remote_base.is_none()
            || remote_base != Some(candidate.base_oid.as_str()) && !merged
        {
            return unavailable(CHECKOUT_CHANGED);
        }
        let pr_state = match pr["state"].as_str() {
            Some("open") if pr["merged"] == false => "open",
            Some("closed") if merged => "merged",
            Some("closed") if pr["merged"] == false => "closed",
            _ => "unknown",
        };
        let mergeability = match (pr_state, pr["mergeable"].as_bool()) {
            ("open", Some(true)) => "mergeable",
            ("open", Some(false)) => "conflicting",
            _ => "unknown",
        };
        let mut ci = json!({"state":"unknown"});
        if let Ok(metadata) = github.fetch_pr_metadata(&url, &url).await {
            if !candidate.actor.is_empty()
                && metadata
                    .viewer_login
                    .as_deref()
                    .is_some_and(|actor| actor != candidate.actor)
            {
                return unavailable(
                    "GitHub is signed in as a different account. Reopen the pull request preview.",
                );
            }
            if metadata.head_ref_oid.as_deref() != Some(candidate.head_oid.as_str()) {
                return unavailable(CHECKOUT_CHANGED);
            }
            // GraphQL can return a rollup for a different head. Only explicit "no checks"
            // or a rollup carrying the exact requested commit may be described as known.
            let bound = match metadata.status_check_rollup.as_ref() {
                Some(None) => true,
                Some(Some(rollup)) => rollup
                    .commit
                    .as_ref()
                    .is_some_and(|c| c.oid == candidate.head_oid),
                None => false,
            };
            if bound {
                let (_, checks, _, _) = metadata.into_fields();
                if checks.state != zeron_proto::change_request_assessment::CiState::Unknown {
                    ci = json!(checks);
                }
            }
        }
        if receipt.expires <= Instant::now()
            || root().await.as_deref() != Some(candidate.checkout.as_path())
            || !same_local_head(github, candidate).await
        {
            return unavailable(CHECKOUT_CHANGED);
        }
        json!({"state":"verified", "number":number, "url":url, "prState":pr_state,
            "mergeability":mergeability, "ci":ci})
    }

    pub(crate) async fn prepare(&self, github: &GitHubCli, session: &str, root: &Path) -> Value {
        match self.inspect(github, root).await {
            Ok(Inspection::Existing(candidate, number, url)) => {
                self.published(session, "existing", candidate, number, url)
            }
            Ok(Inspection::Candidate(candidate, comparison)) => {
                if self.submitted.lock().await.contains(&candidate.target()) {
                    return json!({"state":"uncertain", "reason":INCONCLUSIVE});
                }
                let token = uuid::Uuid::new_v4().to_string();
                let result = json!({"state":"ready", "repo":candidate.repo,
                    "head":candidate.head, "base":candidate.base, "title":candidate.title,
                    "actor":candidate.actor, "headOid":candidate.head_oid,
                    "baseOid":candidate.base_oid, "token":token,
                    "ahead":comparison.ahead, "commits":comparison.commits});
                let Ok(mut pending) = self.pending.lock() else {
                    return unavailable("Could not prepare this pull request.");
                };
                let now = Instant::now();
                pending.retain(|_, lease| lease.expires > now);
                if pending.len() >= 32 && !pending.contains_key(session) {
                    return unavailable(
                        "Too many pull request previews. Try again in two minutes.",
                    );
                }
                pending.insert(
                    session.into(),
                    Confirmation {
                        token,
                        candidate,
                        expires: now + LEASE,
                    },
                );
                result
            }
            Err(error) => unavailable(&error),
        }
    }

    /// Takes the lease before waiting or querying anything; double clicks cannot replay it.
    pub(crate) async fn create<F, Fut>(
        &self,
        github: &GitHubCli,
        session: &str,
        token: &str,
        root: F,
    ) -> Value
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Option<PathBuf>>,
    {
        let lease = self.pending.lock().ok().and_then(|mut pending| {
            let lease = pending.get(session)?;
            if lease.token != token {
                return None;
            }
            pending
                .remove(session)
                .filter(|lease| lease.expires > Instant::now())
        });
        let Some(lease) = lease else {
            return unavailable("Review the pull request again before creating it.");
        };
        let mut submitted = self.submitted.lock().await;
        let Some(root_before) = root().await else {
            return unavailable(CHECKOUT_CHANGED);
        };
        match self.inspect(github, &root_before).await {
            Ok(Inspection::Existing(candidate, number, url))
                if candidate.target() == lease.candidate.target()
                    && candidate.checkout == lease.candidate.checkout =>
            {
                self.published(session, "existing", candidate, number, url)
            }
            Ok(Inspection::Existing(_, _, _)) => unavailable(CHECKOUT_CHANGED),
            Ok(Inspection::Candidate(candidate, _)) => {
                if candidate != lease.candidate
                    || Instant::now() >= lease.expires
                    || root().await.as_deref() != Some(root_before.as_path())
                    || !same_local_head(github, &candidate).await
                {
                    return unavailable(CHECKOUT_CHANGED);
                }
                let target = candidate.target();
                if submitted.contains(&target) {
                    return json!({"state":"uncertain", "reason":INCONCLUSIVE});
                }
                if submitted.len() >= 128 {
                    return unavailable(
                        "Too many pull request submissions in this engine. Open GitHub to continue.",
                    );
                }
                submitted.insert(target);
                let body =
                    json!({"head":candidate.head, "base":candidate.base, "title":candidate.title});
                // GitHub's create endpoint takes refs, not conditional OIDs. We recheck immediately
                // before the call and validate the returned OIDs instead of claiming success on a race.
                match api(
                    github,
                    "POST",
                    format!("repos/{}/pulls", candidate.repo),
                    Some(body),
                )
                .await
                .and_then(|v| {
                    if v["head"]["sha"] != candidate.head_oid
                        || v["base"]["sha"] != candidate.base_oid
                    {
                        return Err(ChangeRequestError::Decode);
                    }
                    matching_pr(&v, &candidate).ok_or(ChangeRequestError::Decode)
                }) {
                    Ok((number, url)) => self.published(session, "created", candidate, number, url),
                    Err(_) => json!({"state":"uncertain", "reason":INCONCLUSIVE}),
                }
            }
            Err(reason) => unavailable(&reason),
        }
    }

    async fn inspect(&self, github: &GitHubCli, root: &Path) -> Result<Inspection, String> {
        let fail = |msg: &str| msg.to_owned();
        // The git subprocess is intentionally local and read-only. Environment overrides
        // could make the approved checkout differ from the repository Git actually reads.
        if [
            "GIT_DIR",
            "GIT_COMMON_DIR",
            "GIT_WORK_TREE",
            "GIT_NAMESPACE",
            "GIT_INDEX_FILE",
        ]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
        {
            return Err(fail("Git is configured to use a different checkout."));
        }
        let git = GitCheckoutInspector::new(github.runner.clone());
        let source = git.inspect(root).await.map_err(|e| e.to_string())?;
        let branch = source.branch;
        let (Some(owner), Some(name), Some(remote)) =
            (branch.owner, branch.repository, branch.remote_name)
        else {
            return Err(fail("Set a GitHub remote and publish the branch first."));
        };
        let repo = format!("{owner}/{name}");
        if branch.host.as_deref() != Some("github.com") || !valid_pr_repository(&repo) {
            return Err(fail("This action requires a github.com repository."));
        }
        let head = branch.head_branch;
        if !valid_branch(&head)
            || branch.local_branch != head
            || branch.upstream_ref.as_deref().map(normalized_upstream)
                != Some(format!("{remote}/{head}").as_str())
        {
            return Err(fail(
                "Publish and track this branch under its current name on GitHub first.",
            ));
        }
        let checkout = source.checkout_root;
        // A plain chat opened within another checkout must not silently target a parent repo.
        if std::fs::canonicalize(&checkout).ok().as_deref() != Some(root) {
            return Err(fail(
                "Open the repository checkout root in this chat first.",
            ));
        }
        let head_oid = local_oid(&git, &checkout).await?;
        let meta = get(github, format!("repos/{repo}")).await?;
        if !same_repo(meta.get("full_name"), &repo) || meta["archived"] == true {
            return Err(fail("This GitHub repository is archived or was renamed."));
        }
        let base: String = meta["default_branch"]
            .as_str()
            .filter(|s| valid_branch(s))
            .ok_or_else(|| fail("Could not verify the repository's default branch."))?
            .into();
        if head == base {
            return Err(fail("Create and publish a feature branch first."));
        }
        let mut candidate = Candidate {
            checkout,
            repo,
            head,
            base,
            head_oid,
            base_oid: String::new(),
            actor: String::new(),
            title: String::new(),
        };
        let query = url_path(
            &format!("repos/{}/pulls", candidate.repo),
            &[
                ("state", "open"),
                ("head", &format!("{owner}:{}", candidate.head)),
                ("base", &candidate.base),
                ("per_page", "2"),
            ],
        );
        let prs = get(github, query).await?;
        let prs = prs
            .as_array()
            .ok_or_else(|| ChangeRequestError::Decode.to_string())?;
        if let Some((pr, number, url)) = prs
            .iter()
            .find_map(|pr| matching_pr(pr, &candidate).map(|(number, url)| (pr, number, url)))
        {
            candidate.title = pr["title"].as_str().map(bounded_title).unwrap_or_default();
            if pr["head"]["sha"] == candidate.head_oid {
                candidate.base_oid = pr["base"]["sha"]
                    .as_str()
                    .filter(|sha| oid(sha))
                    .unwrap_or_default()
                    .into();
            }
            return Ok(Inspection::Existing(candidate, number, url));
        }
        if !prs.is_empty() {
            return Err(ChangeRequestError::Decode.to_string());
        }
        let remote_head = remote_oid(github, &candidate.repo, &candidate.head).await?;
        if candidate.head_oid != remote_head {
            return Err(fail(
                "Publish the exact commits on this branch before creating a pull request.",
            ));
        }
        candidate.base_oid = remote_oid(github, &candidate.repo, &candidate.base).await?;
        // Use verified hex object IDs rather than a user/ref string in the compare endpoint.
        let comparison = get(
            github,
            format!(
                "repos/{}/compare/{}...{}",
                candidate.repo, candidate.base_oid, candidate.head_oid
            ),
        )
        .await?;
        let ahead = comparison["ahead_by"]
            .as_u64()
            .filter(|ahead| *ahead > 0)
            .ok_or_else(|| fail("This branch has no published commits to propose."))?;
        // Without pagination the compare endpoint ends at the newest commit, even on long
        // histories. Display only validated rows from the response we already needed.
        let mut seen = BTreeSet::new();
        let commits = comparison["commits"]
            .as_array()
            .into_iter()
            .flatten()
            .rev()
            .filter_map(|commit| {
                let sha = commit["sha"].as_str().filter(|value| oid(value))?;
                let title = bounded_title(commit["commit"]["message"].as_str()?);
                if title.is_empty() || !seen.insert(sha.to_ascii_lowercase()) {
                    return None;
                }
                let mut known_parents = BTreeSet::new();
                let parents: Vec<_> = commit["parents"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|parent| parent["sha"].as_str())
                    .filter(|parent| {
                        oid(parent)
                            && parent.len() == sha.len()
                            && !parent.eq_ignore_ascii_case(sha)
                            && known_parents.insert(parent.to_ascii_lowercase())
                    })
                    .take(4)
                    .collect();
                let mut row =
                    json!({"sha":&sha[..12], "oid":sha, "title":title, "parentOids":parents});
                if sha.eq_ignore_ascii_case(&candidate.head_oid) {
                    row["ref"] = json!(candidate.head);
                }
                if let Some(login) = commit["author"]["login"].as_str().filter(|s| {
                    !s.is_empty()
                        && s.len() <= 100
                        && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
                }) {
                    row["authorLogin"] = json!(login);
                }
                if let Some(time) = commit["commit"]["author"]["date"]
                    .as_str()
                    .filter(|s| s.len() <= 40)
                    .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                {
                    if time.timestamp() > 0 {
                        row["authorAt"] = json!(time.timestamp());
                    }
                }
                Some(row)
            })
            .take(ahead.min(6) as usize)
            .collect();
        let user = get(github, "user".into()).await?;
        candidate.actor = user["login"]
            .as_str()
            .filter(|login| {
                !login.is_empty()
                    && login.len() <= 100
                    && login
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            })
            .ok_or_else(|| ChangeRequestError::Authentication.to_string())?
            .into();
        let title = git
            .git_required(
                &candidate.checkout,
                &["log", "-1", "--format=%s", &candidate.head_oid, "--"],
            )
            .await
            .map_err(|e| e.to_string())?;
        candidate.title = bounded_title(&title);
        if candidate.title.is_empty() {
            candidate.title = format!("Propose {}", candidate.head)
                .chars()
                .take(160)
                .collect();
        }
        Ok(Inspection::Candidate(
            candidate,
            Comparison { ahead, commits },
        ))
    }
}

impl Candidate {
    fn target(&self) -> (String, String, String) {
        (
            self.repo.to_ascii_lowercase(),
            self.head.clone(),
            self.base.clone(),
        )
    }
}

fn bounded_title(value: &str) -> String {
    let mut display = String::new();
    for ch in value
        .lines()
        .next()
        .unwrap_or_default()
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
    {
        if display.len() + ch.len_utf8() > 160 {
            break;
        }
        display.push(ch);
    }
    display.trim_end().into()
}

fn valid_branch(name: &str) -> bool {
    (1..=200).contains(&name.len())
        && !name.starts_with('-')
        && !name.contains("..")
        && name.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
        })
}

fn oid(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|c| c.is_ascii_hexdigit())
}

async fn local_oid(git: &GitCheckoutInspector, cwd: &Path) -> Result<String, String> {
    git.git_required(cwd, &["rev-parse", "--verify", "HEAD^{commit}"])
        .await
        .ok()
        .filter(|v| oid(v))
        .ok_or_else(|| ChangeRequestError::RepositoryUnavailable.to_string())
}

async fn same_local_head(github: &GitHubCli, candidate: &Candidate) -> bool {
    let git = GitCheckoutInspector::new(github.runner.clone());
    let Ok(source) = git.inspect(&candidate.checkout).await else {
        return false;
    };
    source.checkout_root == candidate.checkout
        && source.branch.local_branch == candidate.head
        && source.branch.head_branch == candidate.head
        && source.branch.host.as_deref() == Some("github.com")
        && source
            .branch
            .owner
            .zip(source.branch.repository)
            .is_some_and(|(o, r)| format!("{o}/{r}").eq_ignore_ascii_case(&candidate.repo))
        && local_oid(&git, &candidate.checkout).await.ok().as_deref()
            == Some(candidate.head_oid.as_str())
}

async fn remote_oid(github: &GitHubCli, repo: &str, branch: &str) -> Result<String, String> {
    let mut url = reqwest::Url::parse(&format!("https://github.com/repos/{repo}/branches"))
        .map_err(|_| ChangeRequestError::Decode.to_string())?;
    url.path_segments_mut()
        .map_err(|_| ChangeRequestError::Decode.to_string())?
        .push(branch);
    let branch_data = get(github, url.path().trim_start_matches('/').into()).await?;
    if branch_data["name"] != branch {
        return Err(ChangeRequestError::Decode.to_string());
    }
    branch_data["commit"]["sha"]
        .as_str()
        .filter(|v| oid(v))
        .map(str::to_owned)
        .ok_or_else(|| ChangeRequestError::Decode.to_string())
}

fn url_path(path: &str, query: &[(&str, &str)]) -> String {
    let mut url = reqwest::Url::parse("https://github.com/").expect("constant URL");
    url.set_path(path);
    url.query_pairs_mut().extend_pairs(query.iter().copied());
    format!(
        "{}?{}",
        url.path().trim_start_matches('/'),
        url.query().unwrap_or_default()
    )
}

fn same_repo(value: Option<&Value>, slug: &str) -> bool {
    value
        .and_then(Value::as_str)
        .is_some_and(|actual| actual.eq_ignore_ascii_case(slug))
}

fn matching_pr(value: &Value, candidate: &Candidate) -> Option<(u64, String)> {
    let number = value["number"].as_u64().filter(|n| *n > 0)?;
    if value["head"]["ref"] != candidate.head
        || value["base"]["ref"] != candidate.base
        || !same_repo(value["head"]["repo"].get("full_name"), &candidate.repo)
        || !same_repo(value["base"]["repo"].get("full_name"), &candidate.repo)
    {
        return None;
    }
    let url = format!("https://github.com/{}/pull/{number}", candidate.repo);
    value["html_url"]
        .as_str()
        .filter(|actual| actual.eq_ignore_ascii_case(&url))?;
    Some((number, url))
}

async fn get(github: &GitHubCli, endpoint: String) -> Result<Value, String> {
    api(github, "GET", endpoint, None)
        .await
        .map_err(|error| error.to_string())
}

async fn api(
    github: &GitHubCli,
    method: &str,
    endpoint: String,
    body: Option<Value>,
) -> Result<Value, ChangeRequestError> {
    let mut request = github_request();
    request.args = vec![
        "api".into(),
        "--hostname".into(),
        "github.com".into(),
        "--method".into(),
        method.into(),
        "-H".into(),
        "Accept: application/vnd.github+json".into(),
    ];
    request.env.push(("GH_DEBUG".into(), String::new()));
    if let Some(body) = body {
        request.args.extend(["--input".into(), "-".into()]);
        request.stdin = Some(serde_json::to_vec(&body).map_err(|_| ChangeRequestError::Decode)?);
    }
    request.args.extend(["--".into(), endpoint]);
    let out = github
        .runner
        .run(request)
        .await
        .map_err(classify_run_error)?;
    if !out.success {
        return Err(classify_github_failure(&out.stderr));
    }
    if out.stdout_truncated {
        return Err(ChangeRequestError::Decode);
    }
    serde_json::from_slice(&out.stdout).map_err(|_| ChangeRequestError::Decode)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct GitHubFixture {
        head: String,
        base: String,
        posted: AtomicUsize,
        existing: AtomicBool,
        moved: AtomicBool,
        timeout: bool,
        status_reads: AtomicUsize,
        status_case: AtomicUsize,
    }

    impl GitHubFixture {
        fn pr(&self) -> Value {
            json!({"number":7,"html_url":"https://github.com/acme/example/pull/7","title":"Already open",
                "head":{"ref":"feature/topic","repo":{"full_name":"acme/example"},"sha":self.head},
                "base":{"ref":"main","repo":{"full_name":"acme/example"},"sha":self.base}})
        }
    }

    #[async_trait]
    impl ProcessRunner for GitHubFixture {
        async fn run(&self, req: ProcessRequest) -> Result<ProcessOutput, ProcessRunError> {
            if req.program == "git" {
                assert_ne!(req.args.first().map(String::as_str), Some("push"));
                return SystemProcessRunner.run(req).await;
            }
            assert_eq!(req.program, "gh");
            assert!(req.cwd.is_none());
            if req.args.get(1).map(String::as_str) == Some("graphql") {
                assert!(req.args.iter().any(|a| a == "number=7"));
                assert!(req.args.iter().any(|a| a.starts_with("query=query(")));
                let ci = match self.status_case.load(Ordering::SeqCst) {
                    5 => {
                        json!({"commit":{"oid":self.base}, "state":"SUCCESS", "contexts":{"totalCount":1}})
                    }
                    3 => {
                        json!({"commit":{"oid":self.head}, "state":"SUCCESS", "contexts":{"totalCount":1}})
                    }
                    _ => Value::Null,
                };
                let response = json!({"data":{"viewer":{"login":"tester"},"repository":{"pullRequest":{
                    "headRefOid":self.head, "statusCheckRollup":ci
                }}}});
                return Ok(ProcessOutput {
                    success: true,
                    stdout: serde_json::to_vec(&response).unwrap(),
                    stderr: vec![],
                    stdout_truncated: false,
                });
            }
            assert!(
                req.args
                    .windows(2)
                    .any(|a| a == ["--hostname", "github.com"])
            );
            let endpoint = req.args.last().unwrap();
            let value = if req.args.windows(2).any(|a| a == ["--method", "POST"]) {
                assert_eq!(endpoint, "repos/acme/example/pulls");
                let body: Value = serde_json::from_slice(&req.stdin.unwrap()).unwrap();
                assert_eq!(
                    body,
                    json!({"head":"feature/topic", "base":"main", "title":"Literal $(do-not-execute) --flag"})
                );
                self.posted.fetch_add(1, Ordering::SeqCst);
                if self.timeout {
                    return Err(ProcessRunError::Timeout);
                }
                self.existing.store(true, Ordering::SeqCst);
                self.pr()
            } else if endpoint == "repos/acme/example/pulls/7" {
                assert!(req.args.windows(2).any(|a| a == ["--method", "GET"]));
                assert!(req.stdin.is_none());
                self.status_reads.fetch_add(1, Ordering::SeqCst);
                let mut pr = self.pr();
                pr["state"] = json!("open");
                pr["merged"] = json!(false);
                pr["mergeable"] = Value::Null;
                pr["body"] = json!("never pass this private body to Lua");
                match self.status_case.load(Ordering::SeqCst) {
                    1 => pr["head"]["repo"]["full_name"] = json!("another/example"),
                    2 => pr["base"]["sha"] = json!(self.head),
                    3 => pr["mergeable"] = json!(false),
                    4 => {
                        pr["state"] = json!("closed");
                        pr["merged"] = json!(true);
                        pr["merged_at"] = json!("2026-12-18T12:00:00Z");
                        pr["base"]["sha"] = json!(self.head);
                    }
                    6 => pr["head"]["sha"] = json!(self.base),
                    7 => {
                        pr["number"] = json!(8);
                        pr["html_url"] = json!("https://github.com/acme/example/pull/8");
                    }
                    _ => {}
                }
                pr
            } else if endpoint == "repos/acme/example" {
                json!({"full_name":"acme/example","default_branch":"main","archived":false})
            } else if endpoint.starts_with("repos/acme/example/pulls?") {
                assert!(endpoint.contains("head=acme%3Afeature%2Ftopic"));
                assert!(endpoint.contains("state=open"));
                if self.existing.load(Ordering::SeqCst) {
                    json!([self.pr()])
                } else {
                    json!([])
                }
            } else if endpoint == "repos/acme/example/branches/feature%2Ftopic" {
                let head = if self.moved.load(Ordering::SeqCst) {
                    self.base.as_str()
                } else {
                    self.head.as_str()
                };
                json!({"name":"feature/topic","commit":{"sha":head}})
            } else if endpoint == "repos/acme/example/branches/main" {
                json!({"name":"main","commit":{"sha":self.base}})
            } else if endpoint.starts_with("repos/acme/example/compare/") {
                assert_eq!(
                    endpoint,
                    &format!("repos/acme/example/compare/{}...{}", self.base, self.head)
                );
                json!({"ahead_by":8, "commits":(0u32..8).map(|n| {
                    let sha = if n == 7 { self.head.clone() } else { format!("{n:040x}") };
                    json!({"sha":sha, "author":{"login":"fixture-user"},"commit":{"message":format!("Subject {n}\n\nNot shown"),
                            "author":{"email":"private@example.invalid","date":"2026-12-18T12:00:00Z"}},
                        "parents":[{"sha":format!("{:040x}", n.saturating_sub(1))},
                            {"sha":self.base}, {"sha":self.base}, {"sha":"not-an-oid"}, {"sha":sha}]})
                }).collect::<Vec<_>>()})
            } else if endpoint == "user" {
                json!({"login":"tester"})
            } else {
                panic!("unexpected test endpoint {endpoint:?}");
            };
            Ok(ProcessOutput {
                success: true,
                stdout: serde_json::to_vec(&value).unwrap(),
                stderr: vec![],
                stdout_truncated: false,
            })
        }
    }

    fn fixture(timeout: bool) -> (tempfile::TempDir, PathBuf, Arc<GitHubFixture>, GitHubCli) {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        let git = |args: &[&str]| {
            let command = std::process::Command::new("git")
                .current_dir(&root)
                .args(args)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env(
                    "GIT_CONFIG_GLOBAL",
                    if cfg!(windows) { "NUL" } else { "/dev/null" },
                )
                .output()
                .unwrap();
            assert!(
                command.status.success(),
                "{args:?}: {}",
                String::from_utf8_lossy(&command.stderr)
            );
            String::from_utf8(command.stdout).unwrap().trim().to_owned()
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "Zeron fixture"]);
        git(&["config", "user.email", "zeron@example.invalid"]);
        git(&["config", "commit.gpgsign", "false"]);
        git(&["commit", "--allow-empty", "-m", "Base"]);
        let base = git(&["rev-parse", "HEAD"]);
        git(&["switch", "-c", "feature/topic"]);
        git(&[
            "commit",
            "--allow-empty",
            "-m",
            "Literal $(do-not-execute) --flag",
        ]);
        let head = git(&["rev-parse", "HEAD"]);
        git(&[
            "remote",
            "add",
            "origin",
            "https://github.com/acme/example.git",
        ]);
        git(&["update-ref", "refs/remotes/origin/feature/topic", &head]);
        git(&["branch", "--set-upstream-to", "origin/feature/topic"]);
        let runner = Arc::new(GitHubFixture {
            head,
            base,
            posted: AtomicUsize::new(0),
            existing: AtomicBool::new(false),
            moved: AtomicBool::new(false),
            timeout,
            status_reads: AtomicUsize::new(0),
            status_case: AtomicUsize::new(0),
        });
        let github = GitHubCli::with_runner(runner.clone());
        (folder, root, runner, github)
    }

    #[tokio::test]
    async fn native_pr_requires_same_chat_fresh_snapshot_and_one_explicit_submit() {
        let (_folder, root, runner, github) = fixture(false);
        let lease = CreateChangeRequests::default();
        let prepared = lease.prepare(&github, "chat-a", &root).await;
        assert_eq!(prepared["state"], "ready", "{prepared}");
        assert_eq!(runner.posted.load(Ordering::SeqCst), 0);
        assert_eq!(prepared["ahead"], 8);
        let commits = prepared["commits"].as_array().unwrap();
        assert_eq!(commits.len(), 6);
        assert_eq!(commits.first().unwrap()["title"], "Subject 7");
        assert_eq!(commits.last().unwrap()["title"], "Subject 2");
        assert_eq!(commits[0]["oid"], runner.head);
        assert_eq!(commits[0]["ref"], "feature/topic");
        assert_eq!(commits[0]["authorLogin"], "fixture-user");
        assert_eq!(commits[0]["authorAt"], 1_797_595_200_u64);
        assert!(!commits[0].to_string().contains("private@example"));
        assert_eq!(
            commits[0]["parentOids"],
            json!([format!("{:040x}", 6), runner.base])
        );
        assert!(commits[1].get("ref").is_none());
        assert_eq!(
            commits[1]["parentOids"],
            json!([format!("{:040x}", 5), runner.base])
        );
        let token = prepared["token"].as_str().unwrap();
        let get_root = || async { Some(root.clone()) };
        assert_eq!(
            lease.create(&github, "chat-b", token, get_root).await["state"],
            "unavailable"
        );
        assert_eq!(
            lease.create(&github, "chat-a", token, get_root).await["state"],
            "created"
        );
        assert_eq!(
            lease.create(&github, "chat-a", token, get_root).await["state"],
            "unavailable"
        );
        let mut existing = lease.prepare(&github, "chat-a", &root).await;
        let receipt = existing.as_object_mut().unwrap().remove("receipt").unwrap();
        assert!(uuid::Uuid::parse_str(receipt.as_str().unwrap()).is_ok());
        assert_eq!(
            existing,
            json!({"state":"existing", "url":"https://github.com/acme/example/pull/7",
            "repo":"acme/example", "head":"feature/topic", "base":"main", "title":"Already open", "number":7})
        );
        assert_eq!(runner.posted.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn native_pr_does_not_post_if_head_moved_or_retry_an_ambiguous_post() {
        let (_folder, root, runner, github) = fixture(true);
        let lease = CreateChangeRequests::default();
        let get_root = || async { Some(root.clone()) };
        let prepared = lease.prepare(&github, "chat", &root).await;
        runner.moved.store(true, Ordering::SeqCst);
        let token = prepared["token"].as_str().unwrap();
        assert_eq!(
            lease.create(&github, "chat", token, get_root).await["state"],
            "unavailable"
        );
        assert_eq!(runner.posted.load(Ordering::SeqCst), 0);
        runner.moved.store(false, Ordering::SeqCst);
        let prepared = lease.prepare(&github, "chat", &root).await;
        assert_eq!(
            lease
                .create(
                    &github,
                    "chat",
                    prepared["token"].as_str().unwrap(),
                    get_root
                )
                .await["state"],
            "uncertain"
        );
        assert_eq!(
            lease.prepare(&github, "other-chat", &root).await["state"],
            "uncertain"
        );
        assert_eq!(runner.posted.load(Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn native_pr_status_displays_only_bound_truthful_state_and_never_posts() {
        let (_folder, root, runner, github) = fixture(false);
        let lease = CreateChangeRequests::default();
        runner.existing.store(true, Ordering::SeqCst);
        for (case, state) in [
            (0, "verified"),
            (1, "unavailable"),
            (2, "unavailable"),
            (3, "verified"),
            (4, "verified"),
            (5, "verified"),
            (6, "unavailable"),
            (7, "unavailable"),
        ] {
            runner.status_case.store(case, Ordering::SeqCst);
            let prepared = lease.prepare(&github, "chat", &root).await;
            let token = prepared["receipt"].as_str().unwrap();
            let get_root = || async { Some(root.clone()) };
            let before = runner.status_reads.load(Ordering::SeqCst);
            assert_eq!(
                lease
                    .read_status(&github, "wrong-chat", token, get_root)
                    .await["state"],
                "unavailable"
            );
            assert_eq!(runner.status_reads.load(Ordering::SeqCst), before);
            let actual = lease.read_status(&github, "chat", token, get_root).await;
            assert_eq!(actual["state"], state, "case {case}, {actual}");
            assert!(actual.get("body").is_none());
            match case {
                0 => {
                    assert_eq!(actual["mergeability"], "unknown");
                    assert_eq!(actual["ci"]["state"], "noChecks");
                    assert_eq!(
                        lease.read_status(&github, "chat", token, get_root).await["state"],
                        "unavailable"
                    );
                }
                3 => {
                    assert_eq!(actual["mergeability"], "conflicting");
                    assert_eq!(actual["ci"], json!({"state":"passed","totalCount":1}));
                }
                4 => {
                    assert_eq!(actual["prState"], "merged");
                    assert_eq!(actual["mergeability"], "unknown");
                }
                5 => assert_eq!(actual["ci"], json!({"state":"unknown"})),
                _ => {}
            }
            assert_eq!(runner.status_reads.load(Ordering::SeqCst), before + 1);
        }
        let prepared = lease.prepare(&github, "chat", &root).await;
        let before = runner.status_reads.load(Ordering::SeqCst);
        let status = lease
            .read_status(
                &github,
                "chat",
                prepared["receipt"].as_str().unwrap(),
                || async { Some(root.join("foreign-checkout")) },
            )
            .await;
        assert_eq!(status["state"], "unavailable");
        assert_eq!(runner.status_reads.load(Ordering::SeqCst), before);
        assert_eq!(runner.posted.load(Ordering::SeqCst), 0);
    }
}
