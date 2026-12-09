//! Orca-inspired Multi-Agent Orchestra engine:
//! DAG task planning, wave-based parallel execution, git worktree isolation,
//! automated verify/retry loops, and final synthesis.
use crate::agent::{self, Agent, AgentEvent, Approval, TurnEnd};
use crate::config::{ApiSettings, Config, OrchestraConfig, OrchestraWorker, Permission, ThinkingLevel};
use crate::mcp::McpPool;
use crate::openai::{self, ChatTarget, Message, StreamEvent, ToolDef};
use crate::project::ProjectInfo;
use crate::tools;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// Hard upper bound for a single `verify_cmd` run (the process tree is killed afterwards).
const VERIFY_TIMEOUT: Duration = Duration::from_secs(20 * 60);
/// Folder (inside the repo root) that holds per-task worktrees and rejected patches.
const ORCH_DIR: &str = ".damask-orch";

/// Unique suffix for temp files created by this process (several tasks may run concurrently).
fn uniq() -> String {
    static N: AtomicU64 = AtomicU64::new(0);
    format!("{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed))
}

/// Model output is loosely typed: accept strings, numbers and `null` wherever reasonable.
fn value_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn de_string_lossy<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(value_to_string(&Value::deserialize(d)?).unwrap_or_default())
}

fn de_opt_string_lossy<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(value_to_string(&Value::deserialize(d)?).filter(|s| !s.is_empty()))
}

fn de_string_list_lossy<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let v = Value::deserialize(d)?;
    let items: Vec<String> = match &v {
        Value::Array(a) => a.iter().filter_map(value_to_string).collect(),
        other => value_to_string(other).into_iter().collect(),
    };
    Ok(items.into_iter().filter(|s| !s.is_empty()).collect())
}

fn de_usize_lossy<'de, D: Deserializer<'de>>(d: D) -> Result<usize, D::Error> {
    let v = Value::deserialize(d)?;
    let n = match &v {
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64)),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    };
    Ok(n.unwrap_or(0).min(usize::MAX as u64) as usize)
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OrchRole {
    Coder,
    Researcher,
    Verifier,
    Reviewer,
}

impl OrchRole {
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "researcher" | "research" | "explorer" => OrchRole::Researcher,
            "verifier" | "verify" | "tester" | "test" | "qa" => OrchRole::Verifier,
            "reviewer" | "review" | "auditor" => OrchRole::Reviewer,
            _ => OrchRole::Coder,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            OrchRole::Coder => "coder",
            OrchRole::Researcher => "researcher",
            OrchRole::Verifier => "verifier",
            OrchRole::Reviewer => "reviewer",
        }
    }

    pub fn is_readonly(&self) -> bool {
        matches!(self, OrchRole::Researcher | OrchRole::Reviewer)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OrchTaskStatus {
    Pending,
    Running,
    Verifying,
    Retrying(u32),
    Done,
    Failed(String),
    Skipped,
}

fn d_coder() -> String {
    "coder".into()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct OrchTask {
    #[serde(default, deserialize_with = "de_string_lossy")]
    pub id: String,
    #[serde(default, deserialize_with = "de_string_lossy")]
    pub title: String,
    #[serde(default = "d_coder", deserialize_with = "de_string_lossy")]
    pub role: String,
    #[serde(default, deserialize_with = "de_usize_lossy")]
    pub worker_idx: usize,
    #[serde(default, deserialize_with = "de_string_list_lossy")]
    pub depends_on: Vec<String>,
    #[serde(default, deserialize_with = "de_string_list_lossy")]
    pub target_files: Vec<String>,
    #[serde(default, deserialize_with = "de_string_lossy")]
    pub prompt: String,
    #[serde(default, deserialize_with = "de_opt_string_lossy")]
    pub verify_cmd: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct OrchPlan {
    #[serde(default, deserialize_with = "de_string_lossy")]
    pub goal: String,
    #[serde(default, deserialize_with = "de_string_lossy")]
    pub summary: String,
    pub tasks: Vec<OrchTask>,
}

#[derive(Clone, Debug)]
pub enum OrchEvent {
    Status(String),
    PlanReady(OrchPlan),
    TaskState { id: String, status: OrchTaskStatus, worker: String, detail: String },
    WorkerLog { id: String, line: String },
    Summary(String),
    Error(String),
    Finished { ok: bool, cancelled: bool },
}

/// Text regions that may contain the plan: every fenced ``` block first, then the whole response.
fn json_candidates(raw: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = raw;
    while let Some(open) = rest.find("```") {
        let after = &rest[open + 3..];
        let body = after.find('\n').map(|i| &after[i + 1..]).unwrap_or(after);
        match body.find("```") {
            Some(end) => {
                out.push(&body[..end]);
                rest = &body[end + 3..];
            }
            None => {
                out.push(body);
                break;
            }
        }
    }
    out.push(raw);
    out
}

/// Find the first JSON object in the response that deserializes as an `OrchPlan`.
/// Tries every `{` so that braces in prose / reasoning before the plan do not break parsing.
fn extract_plan(raw: &str) -> Result<OrchPlan, String> {
    let mut first_err: Option<String> = None;
    let mut saw_brace = false;
    for cand in json_candidates(raw) {
        for (i, _) in cand.match_indices('{') {
            saw_brace = true;
            let mut stream = serde_json::Deserializer::from_str(&cand[i..]).into_iter::<OrchPlan>();
            match stream.next() {
                Some(Ok(plan)) => return Ok(plan),
                Some(Err(e)) => {
                    first_err.get_or_insert_with(|| format!("Invalid plan JSON: {e}"));
                }
                None => {}
            }
        }
    }
    if !saw_brace {
        return Err("No JSON object found in orchestrator response".into());
    }
    Err(first_err.unwrap_or_else(|| "Invalid plan JSON".into()))
}

/// Detect cycles in task dependency graph using Kahn's algorithm.
pub fn has_cycle(tasks: &[OrchTask]) -> bool {
    let idx: HashMap<&str, usize> = tasks.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    let mut indeg = vec![0usize; tasks.len()];
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); tasks.len()];
    for (i, t) in tasks.iter().enumerate() {
        for dep in &t.depends_on {
            if let Some(&d) = idx.get(dep.as_str()) {
                adj[d].push(i);
                indeg[i] += 1;
            }
        }
    }
    let mut q: VecDeque<usize> = indeg.iter().enumerate().filter_map(|(i, &d)| (d == 0).then_some(i)).collect();
    let mut visited = 0usize;
    while let Some(u) = q.pop_front() {
        visited += 1;
        for &v in &adj[u] {
            indeg[v] -= 1;
            if indeg[v] == 0 {
                q.push_back(v);
            }
        }
    }
    visited != tasks.len()
}

/// Parse and validate an `OrchPlan` from raw LLM output.
pub fn parse_plan(raw: &str, goal: &str, worker_count: usize) -> Result<OrchPlan, String> {
    let mut plan = extract_plan(raw)?;
    if plan.goal.trim().is_empty() {
        plan.goal = goal.to_string();
    }
    if plan.tasks.is_empty() {
        return Err("Orchestrator plan contains no tasks".into());
    }
    let wcount = worker_count.max(1);
    let mut seen_ids = HashSet::new();
    for (i, t) in plan.tasks.iter_mut().enumerate() {
        t.id = t.id.trim().to_string();
        if t.id.is_empty() || !seen_ids.insert(t.id.clone()) {
            let mut candidate = format!("t{}", i + 1);
            while !seen_ids.insert(candidate.clone()) {
                candidate.push('_');
            }
            t.id = candidate;
        }
        t.role = OrchRole::from_str_lossy(&t.role).label().to_string();
        t.worker_idx %= wcount;
        if t.verify_cmd.as_deref().is_some_and(|c| c.trim().is_empty()) {
            t.verify_cmd = None;
        }
        if t.prompt.trim().is_empty() {
            if t.title.trim().is_empty() {
                return Err(format!("Task `{}` has neither a prompt nor a title", t.id));
            }
            t.prompt = t.title.clone();
        }
        if t.title.trim().is_empty() {
            t.title = truncate_line(&t.prompt, 60);
        }
    }
    let valid_ids: HashSet<String> = plan.tasks.iter().map(|t| t.id.clone()).collect();
    for t in &mut plan.tasks {
        let mut uniq = HashSet::new();
        let own = t.id.clone();
        for d in &mut t.depends_on {
            *d = d.trim().to_string();
        }
        t.depends_on.retain(|d| d != &own && valid_ids.contains(d) && uniq.insert(d.clone()));
    }
    if has_cycle(&plan.tasks) {
        return Err("Plan dependency graph contains a cycle".into());
    }
    Ok(plan)
}

/// Return indices of all tasks whose dependencies are all in `done` and not yet started/done/failed.
pub fn next_ready_wave(
    tasks: &[OrchTask],
    done: &HashSet<String>,
    failed: &HashSet<String>,
    started: &HashSet<String>,
) -> Vec<usize> {
    tasks
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            !done.contains(&t.id)
                && !failed.contains(&t.id)
                && !started.contains(&t.id)
                && t.depends_on.iter().all(|d| done.contains(d) && !failed.contains(d))
        })
        .map(|(i, _)| i)
        .collect()
}

/// Return indices of pending tasks blocked by at least one failed dependency (to be marked `Skipped`).
pub fn skipped_by_failure(
    tasks: &[OrchTask],
    done: &HashSet<String>,
    failed: &HashSet<String>,
    started: &HashSet<String>,
) -> Vec<usize> {
    tasks
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            !done.contains(&t.id)
                && !failed.contains(&t.id)
                && !started.contains(&t.id)
                && t.depends_on.iter().any(|d| failed.contains(d))
        })
        .map(|(i, _)| i)
        .collect()
}

/// Transitively mark every task blocked by a failed dependency as failed+started.
/// Returns the newly skipped indices in the order they were discovered.
pub fn propagate_skips(
    tasks: &[OrchTask],
    done: &HashSet<String>,
    failed: &mut HashSet<String>,
    started: &mut HashSet<String>,
) -> Vec<usize> {
    let mut all = Vec::new();
    loop {
        let skipped = skipped_by_failure(tasks, done, failed, started);
        if skipped.is_empty() {
            return all;
        }
        for &idx in &skipped {
            failed.insert(tasks[idx].id.clone());
            started.insert(tasks[idx].id.clone());
        }
        all.extend(skipped);
    }
}

/// Run `run(idx)` for every task of a wave on scoped threads and join them.
/// A panicking worker is reported for *its own* task index via `on_panic`.
fn join_wave<T: Send>(
    wave: &[usize],
    run: impl Fn(usize) -> T + Sync,
    on_panic: impl Fn(usize) -> T,
) -> Vec<(usize, T)> {
    std::thread::scope(|s| {
        let run = &run;
        let handles: Vec<_> = wave.iter().map(|&idx| (idx, s.spawn(move || run(idx)))).collect();
        handles
            .into_iter()
            .map(|(idx, h)| (idx, h.join().unwrap_or_else(|_| on_panic(idx))))
            .collect()
    })
}

fn active_model(cfg: &Config) -> String {
    cfg.active_session()
        .map(|s| s.model.clone())
        .filter(|m| !m.trim().is_empty())
        .unwrap_or_else(|| "local-model".into())
}

fn active_thinking(cfg: &Config) -> ThinkingLevel {
    cfg.active_session().map(|s| s.thinking).unwrap_or(ThinkingLevel::Medium)
}

fn orchestrator_api(cfg: &Config, orch: &OrchestraConfig) -> (ApiSettings, String) {
    let mut api = cfg.api.clone();
    if !orch.orchestrator_base_url.trim().is_empty() {
        api.base_url = orch.orchestrator_base_url.trim().to_string();
        api.api_key = orch.orchestrator_api_key.clone();
    }
    // ключ без власної адреси ігнорується: його не можна слати на основний сервер (це може бути інший провайдер)
    if orch.orchestrator_ctx > 0 {
        api.ctx_tokens = orch.orchestrator_ctx;
    }
    let model = if orch.orchestrator_model.trim().is_empty() {
        active_model(cfg)
    } else {
        orch.orchestrator_model.trim().to_string()
    };
    (api, model)
}

fn enabled_workers(cfg: &Config, orch: &OrchestraConfig) -> Vec<OrchestraWorker> {
    let active: Vec<OrchestraWorker> = orch.workers.iter().filter(|w| w.enabled).cloned().collect();
    if !active.is_empty() {
        return active;
    }
    vec![OrchestraWorker {
        name: "Default Worker".into(),
        role: "coder".into(),
        base_url: cfg.api.base_url.clone(),
        api_key: cfg.api.api_key.clone(),
        model: active_model(cfg),
        ctx_tokens: cfg.api.ctx_tokens,
        enabled: true,
    }]
}

fn workspace_overview(cwd: &Path, workers: &[OrchestraWorker]) -> String {
    let mut out = format!("Workspace: {}\nTop-level entries:\n", cwd.display());
    if let Ok(rd) = fs::read_dir(cwd) {
        let mut names: Vec<String> = rd
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                if matches!(name.as_str(), ".git" | "target" | "node_modules" | ".damask-orch") {
                    return None;
                }
                let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                Some(if is_dir { format!("{name}/") } else { name })
            })
            .collect();
        names.sort();
        for n in names.into_iter().take(60) {
            out.push_str(&format!("- {n}\n"));
        }
    }
    let info = ProjectInfo::scan(cwd);
    if let Some((path, text, _)) = info.agents {
        let excerpt: String = text.chars().take(1500).collect();
        out.push_str(&format!("\nProject instructions ({}):\n{}\n", path.display(), excerpt));
    }
    out.push_str("\nAvailable workers:\n");
    for (i, w) in workers.iter().enumerate() {
        let model = if w.model.trim().is_empty() { "(default)" } else { w.model.trim() };
        out.push_str(&format!("- worker_idx={i}: {} (role={}, model={model})\n", w.name, w.role));
    }
    out
}

/// Phase 1: Ask the orchestrator model to decompose `goal` into a validated DAG `OrchPlan`.
pub fn plan_task(
    goal: &str,
    cwd: &Path,
    cfg: &Config,
    orch: &OrchestraConfig,
    cancel: Arc<AtomicBool>,
    tx: &mpsc::Sender<OrchEvent>,
) -> Result<OrchPlan, String> {
    let _ = tx.send(OrchEvent::Status("Planning task DAG…".into()));
    let workers = enabled_workers(cfg, orch);
    let overview = workspace_overview(cwd, &workers);
    let sys = format!(
        "You are an Orca-style Multi-Agent Orchestrator. Decompose the user's goal into a clean DAG of at most 8 focused subtasks.\n\
Maximize safe parallelism by keeping independent subtasks with disjoint target_files in the same wave.\n\
Assign each task a `worker_idx` in 0..{} matching its role (`coder`, `researcher`, `verifier`, `reviewer`).\n\
Return ONLY valid JSON matching this schema (no extra prose):\n\
{{\n\
  \"goal\": \"...\",\n\
  \"summary\": \"1-2 sentence execution strategy\",\n\
  \"tasks\": [\n\
    {{\n\
      \"id\": \"t1\",\n\
      \"title\": \"Short task title\",\n\
      \"role\": \"coder|researcher|verifier|reviewer\",\n\
      \"worker_idx\": 0,\n\
      \"depends_on\": [],\n\
      \"target_files\": [\"src/example.rs\"],\n\
      \"prompt\": \"Self-contained, concrete instructions for the worker\",\n\
      \"verify_cmd\": \"optional Windows cmd.exe check e.g. cargo check or null\"\n\
    }}\n\
  ]\n\
}}",
        workers.len()
    );
    let user = format!("Goal:\n{goal}\n\n{overview}");
    let (mut api, model) = orchestrator_api(cfg, orch);
    api.temperature = 0.2;
    api.max_out_tokens = api.max_out_tokens.max(2048);
    let target = ChatTarget { api: &api, model: &model, thinking: active_thinking(cfg) };
    let msgs = vec![Message::system(&sys), Message::user(&user)];
    let res = openai::stream_chat(&target, &msgs, None, &cancel, &mut |_| {})?;
    if cancel.load(Ordering::Relaxed) || res.cancelled {
        return Err("Cancelled".into());
    }
    let plan = parse_plan(&res.content, goal, workers.len())?;
    let _ = tx.send(OrchEvent::PlanReady(plan.clone()));
    Ok(plan)
}

fn cmd_hidden(prog: &str) -> Command {
    let mut c = Command::new(prog);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(tools::CREATE_NO_WINDOW);
    }
    c
}

/// Run git and return stdout bytes, or a readable error with stderr.
fn git_out(dir: &Path, args: &[&str], envs: &[(&str, &Path)]) -> Result<Vec<u8>, String> {
    let mut c = cmd_hidden("git");
    c.args(args).current_dir(dir).stdin(Stdio::null());
    for (k, v) in envs {
        c.env(k, v);
    }
    let o = c.output().map_err(|e| format!("git {} failed: {e}", args.first().unwrap_or(&"")))?;
    if !o.status.success() {
        return Err(format!("git {} failed: {}", args.first().unwrap_or(&""), String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(o.stdout)
}

fn git_line(dir: &Path, args: &[&str], envs: &[(&str, &Path)]) -> Result<String, String> {
    Ok(String::from_utf8_lossy(&git_out(dir, args, envs)?).trim().to_string())
}

/// Location of `cwd` inside its git repository (worktrees always span the whole repo).
#[derive(Clone, Debug)]
struct GitRepo {
    /// Repository root (`git rev-parse --show-toplevel`).
    top: PathBuf,
    /// `cwd` relative to `top`, `/`-separated with trailing slash, or empty.
    prefix: String,
}

impl GitRepo {
    /// `Some` only for a git work tree that already has a `HEAD` commit.
    fn detect(cwd: &Path) -> Option<Self> {
        if git_line(cwd, &["rev-parse", "--is-inside-work-tree"], &[]).ok()? != "true" {
            return None;
        }
        git_out(cwd, &["rev-parse", "--verify", "--quiet", "HEAD"], &[]).ok()?;
        let top = PathBuf::from(git_line(cwd, &["rev-parse", "--show-toplevel"], &[]).ok()?);
        let prefix = git_line(cwd, &["rev-parse", "--show-prefix"], &[]).ok()?;
        Some(GitRepo { top, prefix })
    }

    fn orch_dir(&self) -> PathBuf {
        self.top.join(ORCH_DIR)
    }

    /// Create `.damask-orch/` with a self-ignoring `.gitignore`, so it never shows up in `git status`.
    fn ensure_orch_dir(&self) -> Result<PathBuf, String> {
        let root = self.orch_dir();
        fs::create_dir_all(&root).map_err(|e| format!("Failed to create {ORCH_DIR}: {e}"))?;
        let ignore = root.join(".gitignore");
        if !ignore.exists() {
            let _ = fs::write(&ignore, "*\n");
        }
        Ok(root)
    }

    /// Commit the *current working tree* (tracked + untracked, honouring .gitignore) without touching
    /// the user's index, branch or stash. Worktrees branch off this commit, so workers see uncommitted
    /// user edits and the results of earlier waves (which are applied to the working tree only),
    /// and their diffs apply cleanly back onto the working tree.
    fn snapshot(&self) -> Result<String, String> {
        let index = std::env::temp_dir().join(format!("damask-orch-{}.index", uniq()));
        let env = [("GIT_INDEX_FILE", index.as_path())];
        let res = (|| {
            // Start from a copy of the real index (keeps the stat cache, so `add -A` stays fast);
            // fall back to HEAD's tree when it cannot be copied.
            let real_index = git_line(&self.top, &["rev-parse", "--git-path", "index"], &[])
                .map(|p| self.top.join(p))
                .ok();
            if !real_index.is_some_and(|p| fs::copy(p, &index).is_ok()) {
                git_out(&self.top, &["read-tree", "HEAD"], &env)?;
            }
            let exclude = format!(":(exclude){ORCH_DIR}");
            git_out(&self.top, &["add", "-A", "--", ".", &exclude], &env)?;
            let tree = git_line(&self.top, &["write-tree"], &env)?;
            let mut c = cmd_hidden("git");
            c.args(["commit-tree", &tree, "-p", "HEAD", "-m", "damask orchestra snapshot"])
                .current_dir(&self.top)
                .stdin(Stdio::null())
                // commit-tree refuses to run without an identity; never depend on the user's config.
                .env("GIT_AUTHOR_NAME", "Damask Orchestra")
                .env("GIT_AUTHOR_EMAIL", "orchestra@damask.local")
                .env("GIT_COMMITTER_NAME", "Damask Orchestra")
                .env("GIT_COMMITTER_EMAIL", "orchestra@damask.local");
            let o = c.output().map_err(|e| format!("git commit-tree failed: {e}"))?;
            if !o.status.success() {
                return Err(format!("git commit-tree failed: {}", String::from_utf8_lossy(&o.stderr).trim()));
            }
            Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
        })();
        let _ = fs::remove_file(&index);
        let _ = fs::remove_file(index.with_extension("index.lock"));
        res
    }

    /// Remove `.damask-orch/` if it holds nothing but our own `.gitignore`.
    fn cleanup_orch_dir(&self) {
        let root = self.orch_dir();
        let Ok(rd) = fs::read_dir(&root) else { return };
        let only_ignore = rd.flatten().all(|e| e.file_name() == ".gitignore");
        if only_ignore {
            let _ = fs::remove_dir_all(&root);
        }
    }
}

fn safe_name(task_id: &str) -> String {
    let s: String = task_id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(48)
        .collect();
    if s.is_empty() { "task".into() } else { s }
}

struct WorktreeGuard {
    repo: PathBuf,
    dir: PathBuf,
}

impl WorktreeGuard {
    /// Detached worktree (no branch is created) checked out at `base` (a snapshot commit).
    fn create(repo: &GitRepo, task_id: &str, base: &str) -> Result<Self, String> {
        let root = repo.ensure_orch_dir()?;
        let dir = root.join(format!("{}-{}", safe_name(task_id), uniq()));
        if dir.exists() {
            let _ = cmd_hidden("git").args(["worktree", "remove", "--force"]).arg(&dir).current_dir(&repo.top).output();
            let _ = fs::remove_dir_all(&dir);
        }
        let out = cmd_hidden("git")
            .args(["worktree", "add", "--detach"])
            .arg(&dir)
            .arg(base)
            .current_dir(&repo.top)
            .output()
            .map_err(|e| format!("git worktree add failed: {e}"))?;
        if !out.status.success() {
            // `worktree add` may leave a half-created directory / registration behind.
            let _ = fs::remove_dir_all(&dir);
            let _ = cmd_hidden("git").args(["worktree", "prune"]).current_dir(&repo.top).output();
            return Err(format!("git worktree add failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(WorktreeGuard { repo: repo.top.clone(), dir })
    }

    /// Binary-safe diff of everything the worker changed relative to the snapshot commit.
    fn capture_diff(&self) -> Result<Vec<u8>, String> {
        // Mark untracked files as intent-to-add so `git diff HEAD` captures newly created files too.
        let _ = cmd_hidden("git").args(["add", "-N", "--", "."]).current_dir(&self.dir).output();
        // Explicit flags override user config (color.ui=always, diff.noprefix, external diff tools)
        // that would otherwise produce a patch `git apply` cannot read.
        git_out(
            &self.dir,
            &["diff", "--binary", "--no-color", "--no-ext-diff", "--src-prefix=a/", "--dst-prefix=b/", "HEAD"],
            &[],
        )
    }
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        let _ = cmd_hidden("git").args(["worktree", "remove", "--force"]).arg(&self.dir).current_dir(&self.repo).output();
        if self.dir.exists() {
            let _ = fs::remove_dir_all(&self.dir);
            let _ = cmd_hidden("git").args(["worktree", "prune"]).current_dir(&self.repo).output();
        }
    }
}

/// Apply a worker patch onto the user's working tree (repo root). Plain `git apply` is atomic
/// and never touches the index or leaves conflict markers. On failure the patch is kept in
/// `.damask-orch/` so the worker's changes are not lost.
fn apply_patch(repo: &GitRepo, task_id: &str, patch: &[u8]) -> Result<(), String> {
    if patch.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(());
    }
    let tmp = std::env::temp_dir().join(format!("damask-orch-{}.patch", uniq()));
    fs::write(&tmp, patch).map_err(|e| format!("Failed to write temp patch: {e}"))?;
    let res = cmd_hidden("git")
        .args(["apply", "--whitespace=nowarn"])
        .arg(&tmp)
        .current_dir(&repo.top)
        .stdin(Stdio::null())
        .output();
    let _ = fs::remove_file(&tmp);
    let err = match res {
        Ok(o) if o.status.success() => return Ok(()),
        Ok(o) => String::from_utf8_lossy(&o.stderr).trim().to_string(),
        Err(e) => e.to_string(),
    };
    let saved = repo
        .ensure_orch_dir()
        .and_then(|root| {
            let p = root.join(format!("rejected-{}-{}.patch", safe_name(task_id), uniq()));
            fs::write(&p, patch).map(|_| p).map_err(|e| e.to_string())
        });
    Err(match saved {
        Ok(p) => format!(
            "git apply failed (conflicts with the working tree): {err}\nWorker changes were saved to {} — apply manually with `git apply --3way`.",
            p.display()
        ),
        Err(e) => format!("git apply failed: {err}\n(could not save the rejected patch: {e})"),
    })
}

/// `cmd /C` executes only the first line, so join multi-line scripts.
fn join_cmd_lines(cmd: &str) -> String {
    cmd.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" && ")
}

/// Run a verification command with cancellation and a timeout; the whole process tree is killed
/// on Stop. Output goes to a temp file, so grandchildren holding the handle cannot block us.
fn run_verify_cmd(cmd: &str, cwd: &Path, cancel: &AtomicBool) -> Result<(), (i32, String)> {
    let log = std::env::temp_dir().join(format!("damask-orch-verify-{}.log", uniq()));
    let files = fs::File::create(&log).and_then(|f| Ok((f.try_clone()?, f)));
    let (out_f, err_f) = files.map_err(|e| (-1, format!("Failed to create verify log: {e}")))?;
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        let mut c = cmd_hidden("cmd");
        // raw_arg: no extra escaping of quotes; /S strips only the outer pair.
        c.args(["/D", "/S", "/C"]).raw_arg(format!("\"{}\"", join_cmd_lines(cmd)));
        c
    };
    #[cfg(not(windows))]
    let mut c = {
        let mut c = cmd_hidden("sh");
        c.args(["-c", cmd]);
        c
    };
    c.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(out_f)
        .stderr(err_f)
        .env("NO_COLOR", "1")
        .env("CARGO_TERM_COLOR", "never");
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => {
            let _ = fs::remove_file(&log);
            return Err((-1, format!("Failed to spawn `{cmd}`: {e}")));
        }
    };
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Ok(st),
            Ok(None) => {}
            Err(e) => break Err(format!("wait error: {e}")),
        }
        let cancelled = cancel.load(Ordering::Relaxed);
        if cancelled || start.elapsed() > VERIFY_TIMEOUT {
            tools::kill_tree(child.id());
            let _ = child.kill();
            let _ = child.wait();
            break Err(if cancelled {
                "Cancelled".to_string()
            } else {
                format!("timed out after {}s, process killed", VERIFY_TIMEOUT.as_secs())
            });
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let bytes = fs::read(&log).unwrap_or_default();
    let _ = fs::remove_file(&log);
    let text = tools::cap_head_tail(tools::strip_ansi(&tools::decode_console(&bytes)));
    match status {
        Ok(st) if st.success() => Ok(()),
        Ok(st) => Err((st.code().unwrap_or(-1), text)),
        Err(note) => Err((-1, format!("{text}\n[{note}]"))),
    }
}

fn truncate_line(s: &str, max: usize) -> String {
    let one: String = s.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).take(max).collect();
    if s.chars().count() > max { format!("{one}…") } else { one }
}

fn worker_config(cfg: &Config, worker: &OrchestraWorker) -> (Config, String) {
    let mut wcfg = cfg.clone();
    wcfg.permission = Permission::Auto;
    if !worker.base_url.trim().is_empty() {
        wcfg.api.base_url = worker.base_url.trim().to_string();
        wcfg.api.api_key = worker.api_key.clone();
    }
    if worker.ctx_tokens > 0 {
        wcfg.api.ctx_tokens = worker.ctx_tokens;
    }
    let model = if worker.model.trim().is_empty() { active_model(cfg) } else { worker.model.trim().to_string() };
    (wcfg, model)
}

/// Execute a single task (optionally inside a git worktree branched off `worktree.1`) with verify &
/// retry loop. Returns `Ok((answer_summary, optional_git_patch))`.
#[allow(clippy::too_many_arguments)]
fn run_single_task(
    task: &OrchTask,
    worker: &OrchestraWorker,
    cwd: &Path,
    cfg: &Config,
    orch: &OrchestraConfig,
    mcp: &Mutex<McpPool>,
    worktree: Option<(&GitRepo, &str)>,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<OrchEvent>,
) -> Result<(String, Option<Vec<u8>>), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".into());
    }
    let role = OrchRole::from_str_lossy(&task.role);
    let _ = tx.send(OrchEvent::TaskState {
        id: task.id.clone(),
        status: OrchTaskStatus::Running,
        worker: worker.name.clone(),
        detail: task.title.clone(),
    });
    let wt_guard = match worktree {
        Some((repo, base)) => Some(WorktreeGuard::create(repo, &task.id, base)?),
        None => None,
    };
    // Worktrees span the whole repo: keep the worker in the same sub-folder as the session cwd.
    let wt_dir = match (&wt_guard, worktree) {
        (Some(g), Some((repo, _))) => {
            let d = if repo.prefix.is_empty() { g.dir.clone() } else { g.dir.join(&repo.prefix) };
            let _ = fs::create_dir_all(&d);
            Some(d)
        }
        _ => None,
    };
    let work_dir = wt_dir.as_deref().unwrap_or(cwd);

    let (wcfg, model) = worker_config(cfg, worker);
    let project = ProjectInfo::scan(work_dir);
    let has_mcp = mcp.lock().map(|p| !p.defs().is_empty()).unwrap_or(false);
    let mut sys = agent::system_prompt(&wcfg, &project, has_mcp);
    sys.push_str(&format!(
        "\n## Orchestra Worker Assignment\nRole: {}\nTask ID: {}\nTitle: {}\n",
        role.label(),
        task.id,
        task.title
    ));
    if !task.target_files.is_empty() {
        sys.push_str(&format!("Target files: {}\n", task.target_files.join(", ")));
    }
    if role.is_readonly() {
        sys.push_str("You are a read-only specialist: inspect and analyze without modifying files.\n");
    }

    let mut history = vec![Message::system(&sys)];
    let target = ChatTarget { api: &wcfg.api, model: &model, thinking: active_thinking(cfg) };
    let chat = |msgs: &[Message], defs: Option<&[ToolDef]>, on_stream: &mut dyn FnMut(StreamEvent)| {
        openai::stream_chat(&target, msgs, defs, cancel, on_stream)
    };
    let task_id = task.id.clone();
    let mut on_agent = |ev: AgentEvent| match ev {
        AgentEvent::ToolStart { name, args, .. } => {
            let _ = tx.send(OrchEvent::WorkerLog { id: task_id.clone(), line: format!("▶ {name} {}", truncate_line(&args, 100)) });
        }
        AgentEvent::Status(s) => {
            let _ = tx.send(OrchEvent::WorkerLog { id: task_id.clone(), line: s });
        }
        AgentEvent::Error(e) => {
            let _ = tx.send(OrchEvent::WorkerLog { id: task_id.clone(), line: format!("ERROR: {e}") });
        }
        // Воркер працює без людини. Запит дозволу тут виникає лише для примусових випадків
        // (небезпечна команда, bash у ролі «лише читання») — їх ніхто не бачить, тож відмовляємо.
        AgentEvent::Ask { tool, detail, reply } => {
            let _ = tx.send(OrchEvent::WorkerLog { id: task_id.clone(), line: format!("⛔ denied {tool}: {}", truncate_line(&detail, 100)) });
            let _ = reply.send(Approval::No);
        }
        _ => {}
    };

    let mut ag = Agent::new(&wcfg, work_dir.to_path_buf(), &chat, cancel, &mut on_agent);
    ag.mcp = Some(mcp);
    ag.plan_only = role.is_readonly();

    let verify_cmd = task.verify_cmd.as_deref().map(str::trim).filter(|c| orch.auto_verify && !c.is_empty());

    let mut last_answer = match ag.run_turn(&mut history, &task.prompt, &[], true)? {
        TurnEnd::Answered(s) => s,
        TurnEnd::Cancelled => return Err("Cancelled".into()),
        // Without a verification step there is no evidence the work is complete: do not merge it as Done.
        TurnEnd::StepLimit if verify_cmd.is_none() => return Err("Reached step limit before finishing the task".into()),
        TurnEnd::StepLimit => "Reached step limit".into(),
    };

    if let Some(cmd) = verify_cmd {
        let mut attempt = 0u32;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Cancelled".into());
            }
            let _ = tx.send(OrchEvent::TaskState {
                id: task.id.clone(),
                status: OrchTaskStatus::Verifying,
                worker: worker.name.clone(),
                detail: format!("Verify: {cmd}"),
            });
            match run_verify_cmd(cmd, work_dir, cancel) {
                Ok(()) => {
                    let _ = tx.send(OrchEvent::WorkerLog { id: task.id.clone(), line: format!("✓ verify passed: {cmd}") });
                    break;
                }
                Err(_) if cancel.load(Ordering::Relaxed) => return Err("Cancelled".into()),
                Err((code, out)) => {
                    let _ = tx.send(OrchEvent::WorkerLog {
                        id: task.id.clone(),
                        line: format!("✗ verify failed (exit {code}): {cmd}"),
                    });
                    attempt += 1;
                    if attempt > orch.max_retries {
                        return Err(format!("Verification `{cmd}` failed (exit {code}):\n{out}"));
                    }
                    let _ = tx.send(OrchEvent::TaskState {
                        id: task.id.clone(),
                        status: OrchTaskStatus::Retrying(attempt),
                        worker: worker.name.clone(),
                        detail: format!("Retry {attempt}/{}", orch.max_retries),
                    });
                    let retry_prompt = format!(
                        "Verification command `{cmd}` failed with exit code {code}.\nOutput:\n{out}\n\nFix the issue and verify before finishing."
                    );
                    last_answer = match ag.run_turn(&mut history, &retry_prompt, &[], true)? {
                        TurnEnd::Answered(s) => s,
                        TurnEnd::Cancelled => return Err("Cancelled".into()),
                        // The next verification run decides; attempts stay bounded by max_retries.
                        TurnEnd::StepLimit => "Reached step limit during retry".into(),
                    };
                }
            }
        }
    }

    let patch = if let Some(g) = &wt_guard { Some(g.capture_diff()?) } else { None };
    Ok((last_answer, patch))
}

fn synthesize_summary(
    plan: &OrchPlan,
    outcomes: &[(String, String, bool, String)],
    cfg: &Config,
    orch: &OrchestraConfig,
    cancel: &AtomicBool,
) -> String {
    let mut report = format!("Goal: {}\n\nTask outcomes:\n", plan.goal);
    for (id, title, ok, detail) in outcomes {
        let tag = if *ok { "DONE" } else { "FAILED" };
        report.push_str(&format!("- [{tag}] {id} ({title}): {}\n", truncate_line(detail, 400)));
    }
    let (mut api, model) = orchestrator_api(cfg, orch);
    api.temperature = 0.2;
    let target = ChatTarget { api: &api, model: &model, thinking: active_thinking(cfg) };
    let msgs = vec![
        Message::system("You are the Orchestrator. Produce a concise final summary of completed work, verification results, and any remaining issues."),
        Message::user(&report),
    ];
    match openai::stream_chat(&target, &msgs, None, cancel, &mut |_| {}) {
        Ok(res) if !res.content.is_empty() => res.content,
        _ => report,
    }
}

/// Phase 2 & 3: Execute DAG waves with optional worktree isolation, verify/retry, and final synthesis.
pub fn execute_plan(
    plan: &OrchPlan,
    cwd: &Path,
    cfg: &Config,
    orch: &OrchestraConfig,
    mcp: &Mutex<McpPool>,
    cancel: Arc<AtomicBool>,
    tx: &mpsc::Sender<OrchEvent>,
) -> bool {
    let workers = enabled_workers(cfg, orch);
    let repo = GitRepo::detect(cwd);
    let can_worktree = orch.use_worktrees && repo.is_some();
    let mut done = HashSet::new();
    let mut failed = HashSet::new();
    let mut started = HashSet::new();
    let mut outcomes: Vec<(String, String, bool, String)> = Vec::new();
    let mut wave_num = 0usize;

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        // Propagate skips transitively for any task whose dependency failed.
        for idx in propagate_skips(&plan.tasks, &done, &mut failed, &mut started) {
            let t = &plan.tasks[idx];
            let wname = workers[t.worker_idx % workers.len()].name.clone();
            let _ = tx.send(OrchEvent::TaskState {
                id: t.id.clone(),
                status: OrchTaskStatus::Skipped,
                worker: wname,
                detail: "Skipped due to failed dependency".into(),
            });
            outcomes.push((t.id.clone(), t.title.clone(), false, "Skipped due to failed dependency".into()));
        }

        let wave = next_ready_wave(&plan.tasks, &done, &failed, &started);
        if wave.is_empty() {
            break;
        }
        wave_num += 1;
        let _ = tx.send(OrchEvent::Status(format!("Wave {wave_num}: running {} task(s)…", wave.len())));
        for &idx in &wave {
            started.insert(plan.tasks[idx].id.clone());
        }

        let all_readonly = wave.iter().all(|&i| OrchRole::from_str_lossy(&plan.tasks[i].role).is_readonly());
        // One snapshot of the current working tree per wave: all worktrees of the wave branch off it.
        let wave_base: Option<(&GitRepo, String)> = match &repo {
            Some(r) if can_worktree && wave.len() > 1 && !all_readonly => match r.snapshot() {
                Ok(sha) => Some((r, sha)),
                Err(e) => {
                    let _ = tx.send(OrchEvent::Status(format!("Worktree snapshot failed, running wave sequentially: {e}")));
                    None
                }
            },
            _ => None,
        };
        let use_wt_wave = wave_base.is_some();
        let run_parallel = wave.len() > 1 && (all_readonly || use_wt_wave);
        let worker_of = |idx: usize| &workers[plan.tasks[idx].worker_idx % workers.len()];

        let results: Vec<(usize, Result<(String, Option<Vec<u8>>), String>)> = if run_parallel {
            join_wave(
                &wave,
                |idx| {
                    let task = &plan.tasks[idx];
                    let wt = wave_base
                        .as_ref()
                        .filter(|_| !OrchRole::from_str_lossy(&task.role).is_readonly())
                        .map(|(r, sha)| (*r, sha.as_str()));
                    run_single_task(task, worker_of(idx), cwd, cfg, orch, mcp, wt, &cancel, tx)
                },
                |_| Err("Worker thread panicked".into()),
            )
        } else {
            let mut out = Vec::with_capacity(wave.len());
            for &idx in &wave {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let r = run_single_task(&plan.tasks[idx], worker_of(idx), cwd, cfg, orch, mcp, None, &cancel, tx);
                out.push((idx, r));
            }
            out
        };

        for (idx, res) in results {
            let task = &plan.tasks[idx];
            let wname = worker_of(idx).name.clone();
            match res {
                Ok((answer, patch)) => {
                    let applied = match (patch, &repo) {
                        (Some(p), Some(r)) => apply_patch(r, &task.id, &p),
                        _ => Ok(()),
                    };
                    if let Err(e) = applied {
                        failed.insert(task.id.clone());
                        let _ = tx.send(OrchEvent::TaskState {
                            id: task.id.clone(),
                            status: OrchTaskStatus::Failed(e.clone()),
                            worker: wname,
                            detail: e.clone(),
                        });
                        outcomes.push((task.id.clone(), task.title.clone(), false, e));
                        continue;
                    }
                    done.insert(task.id.clone());
                    let _ = tx.send(OrchEvent::TaskState {
                        id: task.id.clone(),
                        status: OrchTaskStatus::Done,
                        worker: wname,
                        detail: truncate_line(&answer, 120),
                    });
                    outcomes.push((task.id.clone(), task.title.clone(), true, answer));
                }
                Err(e) => {
                    failed.insert(task.id.clone());
                    let _ = tx.send(OrchEvent::TaskState {
                        id: task.id.clone(),
                        status: OrchTaskStatus::Failed(e.clone()),
                        worker: wname,
                        detail: e.clone(),
                    });
                    outcomes.push((task.id.clone(), task.title.clone(), false, e));
                }
            }
        }
    }

    if let Some(r) = &repo {
        r.cleanup_orch_dir();
    }

    let cancelled = cancel.load(Ordering::Relaxed);
    if !cancelled && !outcomes.is_empty() {
        let _ = tx.send(OrchEvent::Status("Synthesizing final summary…".into()));
        let summary = synthesize_summary(plan, &outcomes, cfg, orch, &cancel);
        let _ = tx.send(OrchEvent::Summary(summary));
    }

    let ok = !cancelled && failed.is_empty() && done.len() == plan.tasks.len();
    let _ = tx.send(OrchEvent::Finished { ok, cancelled });
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_task(id: &str, deps: &[&str]) -> OrchTask {
        OrchTask {
            id: id.into(),
            title: format!("Task {id}"),
            role: "coder".into(),
            worker_idx: 0,
            depends_on: deps.iter().map(|s| (*s).into()).collect(),
            target_files: vec![],
            prompt: "do it".into(),
            verify_cmd: None,
        }
    }

    #[test]
    fn parse_plan_handles_fenced_json_and_normalizes() {
        let raw = r#"Here is the plan:
```json
{
  "summary": "Parallel split",
  "tasks": [
    {"id": "a", "title": "Init", "role": "RESEARCH", "worker_idx": 5, "depends_on": ["ghost", "a"], "prompt": "inspect"},
    {"id": "b", "title": "Build", "role": "coder", "worker_idx": 3, "depends_on": ["a", "a"], "prompt": "code", "verify_cmd": "cargo check"}
  ]
}
```
Done."#;
        let plan = parse_plan(raw, "Ship feature", 2).unwrap();
        assert_eq!(plan.goal, "Ship feature");
        assert_eq!(plan.tasks.len(), 2);
        assert_eq!(plan.tasks[0].role, "researcher");
        assert_eq!(plan.tasks[0].worker_idx, 1);
        assert!(plan.tasks[0].depends_on.is_empty());
        assert_eq!(plan.tasks[1].worker_idx, 1);
        assert_eq!(plan.tasks[1].depends_on, vec!["a"]);
        assert_eq!(plan.tasks[1].verify_cmd.as_deref(), Some("cargo check"));
    }

    #[test]
    fn parse_plan_handles_raw_json() {
        let raw = r#"{"goal":"Fix bug","tasks":[{"id":"t1","title":"Fix","prompt":"patch it"}]}"#;
        let plan = parse_plan(raw, "ignored", 3).unwrap();
        assert_eq!(plan.goal, "Fix bug");
        assert_eq!(plan.tasks[0].role, "coder");
        assert_eq!(plan.tasks[0].worker_idx, 0);
    }

    #[test]
    fn parse_plan_rejects_cycles() {
        let raw = r#"{"goal":"Cycle","tasks":[
            {"id":"a","title":"A","depends_on":["b"],"prompt":"x"},
            {"id":"b","title":"B","depends_on":["c"],"prompt":"y"},
            {"id":"c","title":"C","depends_on":["a"],"prompt":"z"}
        ]}"#;
        let err = parse_plan(raw, "Cycle", 2).unwrap_err();
        assert!(err.contains("cycle"), "expected cycle error, got: {err}");
    }

    #[test]
    fn wave_scheduler_diamond_dag() {
        let tasks = vec![
            mk_task("a", &[]),
            mk_task("b", &["a"]),
            mk_task("c", &["a"]),
            mk_task("d", &["b", "c"]),
        ];
        let (mut done, failed, mut started) = (HashSet::new(), HashSet::new(), HashSet::new());

        let w1 = next_ready_wave(&tasks, &done, &failed, &started);
        assert_eq!(w1, vec![0]);
        started.insert("a".into());
        done.insert("a".into());

        let w2 = next_ready_wave(&tasks, &done, &failed, &started);
        assert_eq!(w2, vec![1, 2]);
        for id in ["b", "c"] {
            started.insert(id.into());
            done.insert(id.into());
        }

        let w3 = next_ready_wave(&tasks, &done, &failed, &started);
        assert_eq!(w3, vec![3]);
        started.insert("d".into());
        done.insert("d".into());

        assert!(next_ready_wave(&tasks, &done, &failed, &started).is_empty());
    }

    #[test]
    fn wave_scheduler_failure_propagation() {
        let tasks = vec![
            mk_task("a", &[]),
            mk_task("b", &["a"]),
            mk_task("c", &["b"]),
            mk_task("independent", &[]),
        ];
        let done = HashSet::new();
        let mut failed: HashSet<String> = ["a".into()].into_iter().collect();
        let mut started: HashSet<String> = ["a".into()].into_iter().collect();

        assert_eq!(next_ready_wave(&tasks, &done, &failed, &started), vec![3]);
        assert_eq!(skipped_by_failure(&tasks, &done, &failed, &started), vec![1]);

        failed.insert("b".into());
        started.insert("b".into());
        assert_eq!(skipped_by_failure(&tasks, &done, &failed, &started), vec![2]);
    }

    // ---------- plan parsing robustness ----------

    #[test]
    fn parse_plan_accepts_loosely_typed_fields() {
        let raw = r#"{"tasks":[
            {"id": 1, "title": "One", "prompt": "p1", "depends_on": null, "worker_idx": "1", "target_files": "src/a.rs", "verify_cmd": ""},
            {"id": 2, "title": null, "prompt": "do the second thing", "depends_on": [1, " 1 "], "worker_idx": -3, "role": null},
            {"id": "3", "title": "Only title", "depends_on": "2", "summary": 5}
        ]}"#;
        let plan = parse_plan(raw, "G", 2).unwrap();
        let t = &plan.tasks;
        assert_eq!(t[0].id, "1");
        assert!(t[0].depends_on.is_empty());
        assert_eq!(t[0].worker_idx, 1);
        assert_eq!(t[0].target_files, vec!["src/a.rs"]);
        assert_eq!(t[0].verify_cmd, None);
        assert_eq!(t[1].depends_on, vec!["1"], "numeric and padded deps resolve to the same id once");
        assert_eq!(t[1].worker_idx, 0);
        assert_eq!(t[1].role, "coder");
        assert_eq!(t[1].title, "do the second thing", "missing title falls back to the prompt");
        assert_eq!(t[2].prompt, "Only title", "missing prompt falls back to the title");
        assert_eq!(t[2].depends_on, vec!["2"]);
    }

    #[test]
    fn parse_plan_rejects_task_without_prompt_and_title() {
        let err = parse_plan(r#"{"tasks":[{"id":"a"}]}"#, "G", 1).unwrap_err();
        assert!(err.contains("neither a prompt nor a title"), "{err}");
    }

    #[test]
    fn parse_plan_skips_braces_in_prose_and_non_json_fences() {
        let raw = "I considered {option A} and {option B}.\n```text\nfn x() { }\n```\nPlan:\n```json\n{\"goal\":\"g\",\"tasks\":[{\"id\":\"t1\",\"title\":\"T\",\"prompt\":\"p\"}]}\n```\nThanks {bye}";
        let plan = parse_plan(raw, "ignored", 1).unwrap();
        assert_eq!(plan.goal, "g");
        assert_eq!(plan.tasks.len(), 1);

        let unfenced = "Reasoning {not json}. {\"tasks\":[{\"id\":\"x\",\"prompt\":\"p\"}]} trailing {junk}";
        let plan = parse_plan(unfenced, "G", 1).unwrap();
        assert_eq!(plan.tasks[0].id, "x");
    }

    #[test]
    fn parse_plan_reports_missing_or_invalid_json() {
        assert!(parse_plan("no json here", "G", 1).unwrap_err().contains("No JSON"));
        assert!(parse_plan("{\"tasks\": [ {\"id\": } ]}", "G", 1).unwrap_err().contains("Invalid plan JSON"));
        assert!(parse_plan("{\"tasks\": []}", "G", 1).unwrap_err().contains("no tasks"));
    }

    #[test]
    fn parse_plan_dedupes_ids_and_keeps_dag_valid() {
        let raw = r#"{"tasks":[
            {"id":"a","title":"A","prompt":"x"},
            {"id":"a","title":"A2","prompt":"y","depends_on":["a"]},
            {"id":"","title":"Blank","prompt":"z","depends_on":["a"]}
        ]}"#;
        let plan = parse_plan(raw, "G", 1).unwrap();
        let ids: Vec<&str> = plan.tasks.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "t2", "t3"]);
        assert_eq!(plan.tasks[1].depends_on, vec!["a"]);
        assert!(!has_cycle(&plan.tasks));
    }

    // ---------- scheduling / failure propagation ----------

    #[test]
    fn propagate_skips_is_transitive_and_spares_independent_branches() {
        let tasks = vec![
            mk_task("a", &[]),
            mk_task("b", &["a"]),
            mk_task("c", &["b"]),
            mk_task("d", &["c", "ok"]),
            mk_task("ok", &[]),
        ];
        let done: HashSet<String> = ["ok".into()].into_iter().collect();
        let mut failed: HashSet<String> = ["a".into()].into_iter().collect();
        let mut started: HashSet<String> = ["a".into(), "ok".into()].into_iter().collect();
        let skipped = propagate_skips(&tasks, &done, &mut failed, &mut started);
        assert_eq!(skipped, vec![1, 2, 3]);
        assert!(failed.contains("d") && started.contains("d"));
        assert!(!failed.contains("ok"));
        assert!(propagate_skips(&tasks, &done, &mut failed, &mut started).is_empty());
    }

    /// Drive the scheduler the same way `execute_plan` does, with a fake runner.
    fn simulate(tasks: &[OrchTask], fails: &[&str]) -> (Vec<Vec<String>>, HashSet<String>, HashSet<String>) {
        let (mut done, mut failed, mut started) = (HashSet::new(), HashSet::new(), HashSet::new());
        let mut waves = Vec::new();
        for _ in 0..=tasks.len() + 1 {
            propagate_skips(tasks, &done, &mut failed, &mut started);
            let wave = next_ready_wave(tasks, &done, &failed, &started);
            if wave.is_empty() {
                return (waves, done, failed);
            }
            let ids: Vec<String> = wave.iter().map(|&i| tasks[i].id.clone()).collect();
            for id in &ids {
                assert!(started.insert(id.clone()), "task {id} scheduled twice");
                if fails.contains(&id.as_str()) {
                    failed.insert(id.clone());
                } else {
                    done.insert(id.clone());
                }
            }
            waves.push(ids);
        }
        panic!("scheduler did not terminate");
    }

    #[test]
    fn scheduler_runs_every_task_once_and_terminates_on_failure() {
        let tasks = vec![
            mk_task("a", &[]),
            mk_task("b", &["a"]),
            mk_task("c", &["a"]),
            mk_task("d", &["b", "c"]),
            mk_task("e", &[]),
            mk_task("f", &["e"]),
        ];
        let (waves, done, failed) = simulate(&tasks, &[]);
        assert_eq!(waves, vec![vec!["a", "e"], vec!["b", "c", "f"], vec!["d"]]);
        assert_eq!(done.len(), tasks.len());
        assert!(failed.is_empty());

        let (waves, done, failed) = simulate(&tasks, &["c"]);
        assert_eq!(waves, vec![vec!["a", "e"], vec!["b", "c", "f"]]);
        assert!(failed.contains("c") && failed.contains("d"), "d must be skipped, not left pending");
        assert_eq!(done.len() + failed.len(), tasks.len());
    }

    #[test]
    fn join_wave_reports_panic_for_the_right_task() {
        let res = join_wave(
            &[4, 7, 9],
            |idx| {
                if idx == 7 {
                    panic!("boom");
                }
                Ok::<usize, String>(idx * 10)
            },
            |_| Err("panicked".to_string()),
        );
        assert_eq!(res, vec![(4, Ok(40)), (7, Err("panicked".to_string())), (9, Ok(90))]);
    }

    // ---------- git worktree isolation (temp repos only) ----------

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("damask-orch-test-{tag}-{}", uniq()));
            fs::create_dir_all(&p).unwrap();
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let o = cmd_hidden("git").args(args).current_dir(dir).output().expect("git");
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).to_string()
    }

    /// Temp repo with one commit; `None` when git is unavailable.
    fn temp_repo(tag: &str) -> Option<TempDir> {
        cmd_hidden("git").arg("--version").output().ok()?.status.success().then_some(())?;
        let t = TempDir::new(tag);
        git(&t.0, &["init", "-q"]);
        git(&t.0, &["config", "core.autocrlf", "false"]);
        git(&t.0, &["config", "user.name", "Test"]);
        git(&t.0, &["config", "user.email", "test@example.invalid"]);
        git(&t.0, &["config", "commit.gpgsign", "false"]);
        fs::write(t.0.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        fs::write(t.0.join(".gitignore"), "ignored.log\n").unwrap();
        fs::create_dir_all(t.0.join("sub")).unwrap();
        fs::write(t.0.join("sub").join("s.txt"), "sub\n").unwrap();
        git(&t.0, &["add", "-A"]);
        git(&t.0, &["commit", "-q", "-m", "init"]);
        Some(t)
    }

    #[test]
    fn git_repo_detect_handles_non_git_and_subdirs() {
        let plain = TempDir::new("plain");
        assert!(GitRepo::detect(&plain.0).is_none(), "non-git folder must not use worktrees");
        let Some(t) = temp_repo("detect") else { return };
        assert_eq!(GitRepo::detect(&t.0).unwrap().prefix, "");
        assert_eq!(GitRepo::detect(&t.0.join("sub")).unwrap().prefix, "sub/");
    }

    #[test]
    fn snapshot_captures_working_tree_without_touching_user_state() {
        let Some(t) = temp_repo("snap") else { return };
        let repo = GitRepo::detect(&t.0).unwrap();
        let head_before = git(&t.0, &["rev-parse", "HEAD"]);
        fs::write(t.0.join("a.txt"), "one\nTWO (uncommitted)\nthree\n").unwrap();
        fs::write(t.0.join("new.txt"), "untracked\n").unwrap();
        fs::write(t.0.join("ignored.log"), "noise\n").unwrap();
        repo.ensure_orch_dir().unwrap();
        fs::write(repo.orch_dir().join("junk.patch"), "x").unwrap();
        let status_before = git(&t.0, &["status", "--porcelain"]);

        let sha = repo.snapshot().unwrap();
        let files = git(&t.0, &["ls-tree", "-r", "--name-only", &sha]);
        assert!(files.lines().any(|l| l == "new.txt"), "untracked files must be in the snapshot: {files}");
        assert!(!files.contains("ignored.log") && !files.contains(ORCH_DIR), "{files}");
        assert_eq!(git(&t.0, &["show", &format!("{sha}:a.txt")]), "one\nTWO (uncommitted)\nthree\n");

        assert_eq!(git(&t.0, &["rev-parse", "HEAD"]), head_before, "HEAD must not move");
        assert_eq!(git(&t.0, &["status", "--porcelain"]), status_before, "index/working tree must be untouched");
        assert!(!status_before.contains(ORCH_DIR), ".damask-orch must ignore itself: {status_before}");
    }

    #[test]
    fn worktree_roundtrip_preserves_bytes_and_cleans_up() {
        let Some(t) = temp_repo("wt") else { return };
        let repo = GitRepo::detect(&t.0).unwrap();
        // Uncommitted user edit that the worker must see and keep.
        fs::write(t.0.join("a.txt"), "one\ntwo-user\nthree\n").unwrap();
        let base = repo.snapshot().unwrap();
        let cp1251: &[u8] = b"\xcf\xf0\xe8\xe2\xb3\xf2\n"; // not valid UTF-8
        let binary: &[u8] = &[0u8, 159, 146, 150, 0, 255, 10];
        let patch = {
            let g = WorktreeGuard::create(&repo, "t/1 bad:name", &base).unwrap();
            assert!(g.dir.starts_with(repo.orch_dir()));
            assert_eq!(fs::read_to_string(g.dir.join("a.txt")).unwrap(), "one\ntwo-user\nthree\n");
            fs::write(g.dir.join("a.txt"), "one\ntwo-user\nthree\nfour\n").unwrap();
            fs::write(g.dir.join("legacy.txt"), cp1251).unwrap();
            fs::write(g.dir.join("blob.bin"), binary).unwrap();
            let p = g.capture_diff().unwrap();
            assert!(!p.is_empty());
            p
        };
        // Guard dropped: worktree registration and directory are gone, no branch was created.
        assert_eq!(git(&t.0, &["worktree", "list", "--porcelain"]).matches("worktree ").count(), 1);
        assert_eq!(git(&t.0, &["branch", "--list"]).lines().count(), 1);

        apply_patch(&repo, "t1", &patch).unwrap();
        assert_eq!(fs::read_to_string(t.0.join("a.txt")).unwrap(), "one\ntwo-user\nthree\nfour\n");
        assert_eq!(fs::read(t.0.join("legacy.txt")).unwrap(), cp1251);
        assert_eq!(fs::read(t.0.join("blob.bin")).unwrap(), binary);
        assert_eq!(git(&t.0, &["diff", "--cached", "--name-only"]), "", "the user's index must stay untouched");
        repo.cleanup_orch_dir();
        assert!(!repo.orch_dir().exists());
    }

    #[test]
    fn conflicting_patch_is_saved_not_merged_with_markers() {
        let Some(t) = temp_repo("conflict") else { return };
        let repo = GitRepo::detect(&t.0).unwrap();
        let base = repo.snapshot().unwrap();
        let patch = {
            let g = WorktreeGuard::create(&repo, "w", &base).unwrap();
            fs::write(g.dir.join("a.txt"), "one\nworker\nthree\n").unwrap();
            g.capture_diff().unwrap()
        };
        fs::write(t.0.join("a.txt"), "one\nuser\nthree\n").unwrap();
        git(&t.0, &["add", "a.txt"]);
        let err = apply_patch(&repo, "w", &patch).unwrap_err();
        assert!(err.contains("saved to"), "{err}");
        assert_eq!(fs::read_to_string(t.0.join("a.txt")).unwrap(), "one\nuser\nthree\n", "no conflict markers");
        let saved: Vec<_> = fs::read_dir(repo.orch_dir()).unwrap().flatten().filter(|e| e.file_name() != ".gitignore").collect();
        assert_eq!(saved.len(), 1);
        assert_eq!(fs::read(saved[0].path()).unwrap(), patch);
        repo.cleanup_orch_dir();
        assert!(repo.orch_dir().exists(), "a rejected patch must survive cleanup");
    }

    #[test]
    fn worktree_in_subdir_session_applies_to_repo_root_paths() {
        let Some(t) = temp_repo("subdir") else { return };
        let repo = GitRepo::detect(&t.0.join("sub")).unwrap();
        let base = repo.snapshot().unwrap();
        let patch = {
            let g = WorktreeGuard::create(&repo, "s", &base).unwrap();
            let work = g.dir.join(&repo.prefix);
            fs::write(work.join("s.txt"), "sub changed\n").unwrap();
            g.capture_diff().unwrap()
        };
        apply_patch(&repo, "s", &patch).unwrap();
        assert_eq!(fs::read_to_string(t.0.join("sub").join("s.txt")).unwrap(), "sub changed\n");
    }

    // ---------- verification command ----------

    #[test]
    fn verify_cmd_reports_exit_code_and_output() {
        let t = TempDir::new("verify");
        let no = AtomicBool::new(false);
        assert!(run_verify_cmd("echo ok", &t.0, &no).is_ok());
        let (code, out) = run_verify_cmd("echo failing-output && exit 3", &t.0, &no).unwrap_err();
        assert_eq!(code, 3);
        assert!(out.contains("failing-output"), "{out}");
        // Quotes must reach the shell unmangled.
        #[cfg(windows)]
        let (code, out) = run_verify_cmd("echo \"a b\" && exit 5", &t.0, &no).unwrap_err();
        #[cfg(not(windows))]
        let (code, out) = run_verify_cmd("echo \"a b\"; exit 5", &t.0, &no).unwrap_err();
        assert_eq!(code, 5);
        assert!(out.contains("a b") && !out.contains('\\'), "{out}");
    }

    #[test]
    fn verify_cmd_honours_cancel() {
        let t = TempDir::new("verify-cancel");
        let cancel = AtomicBool::new(true);
        #[cfg(windows)]
        let cmd = "ping -n 30 127.0.0.1 >nul";
        #[cfg(not(windows))]
        let cmd = "sleep 30";
        let start = Instant::now();
        let err = run_verify_cmd(cmd, &t.0, &cancel).unwrap_err();
        assert!(start.elapsed() < Duration::from_secs(10), "verify must stop promptly on cancel");
        assert!(err.1.contains("Cancelled"), "{err:?}");
    }
}
