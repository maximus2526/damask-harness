//! Orca-inspired Multi-Agent Orchestra engine:
//! DAG task planning, wave-based parallel execution, git worktree isolation,
//! automated verify/retry loops, and final synthesis.
use crate::agent::{self, Agent, AgentEvent, Approval, TurnEnd};
use crate::config::{ApiSettings, Config, OrchestraConfig, OrchestraWorker, Permission, ThinkingLevel};
use crate::mcp::McpPool;
use crate::openai::{self, ChatTarget, Message, StreamEvent, ToolDef};
use crate::project::ProjectInfo;
use crate::tools;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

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
    pub id: String,
    pub title: String,
    #[serde(default = "d_coder")]
    pub role: String,
    #[serde(default)]
    pub worker_idx: usize,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub target_files: Vec<String>,
    pub prompt: String,
    #[serde(default)]
    pub verify_cmd: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct OrchPlan {
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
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

/// Extract JSON from ```json ... ``` fenced block or first `{`..last `}`.
fn extract_json_slice(raw: &str) -> Option<&str> {
    if let Some(fence) = raw.find("```json").or_else(|| raw.find("```")) {
        let after = &raw[fence + 3..];
        let body = after.find('\n').map(|i| &after[i + 1..]).unwrap_or(after);
        let inside = body.find("```").map(|end| &body[..end]).unwrap_or(body);
        if let (Some(a), Some(b)) = (inside.find('{'), inside.rfind('}')) {
            if a <= b {
                return Some(&inside[a..=b]);
            }
        }
    }
    let a = raw.find('{')?;
    let b = raw.rfind('}')?;
    (a <= b).then_some(&raw[a..=b])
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
    let slice = extract_json_slice(raw).ok_or_else(|| "No JSON object found in orchestrator response".to_string())?;
    let mut plan: OrchPlan = serde_json::from_str(slice).map_err(|e| format!("Invalid plan JSON: {e}"))?;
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
    }
    let valid_ids: HashSet<String> = plan.tasks.iter().map(|t| t.id.clone()).collect();
    for t in &mut plan.tasks {
        let mut uniq = HashSet::new();
        let own = t.id.clone();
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
    } else if !orch.orchestrator_api_key.trim().is_empty() {
        api.api_key = orch.orchestrator_api_key.clone();
    }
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

fn is_git_repo(cwd: &Path) -> bool {
    let ok_tree = cmd_hidden("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .current_dir(cwd)
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false);
    if !ok_tree {
        return false;
    }
    cmd_hidden("git")
        .args(["rev-parse", "--verify", "HEAD"])
        .current_dir(cwd)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

struct WorktreeGuard {
    repo: PathBuf,
    dir: PathBuf,
}

impl WorktreeGuard {
    fn create(repo: &Path, task_id: &str) -> Result<Self, String> {
        let safe: String = task_id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect();
        let root = repo.join(".damask-orch");
        fs::create_dir_all(&root).map_err(|e| format!("Failed to create .damask-orch: {e}"))?;
        let dir = root.join(format!("{safe}-{}", std::process::id()));
        if dir.exists() {
            let _ = cmd_hidden("git").args(["worktree", "remove", "--force"]).arg(&dir).current_dir(repo).output();
            let _ = fs::remove_dir_all(&dir);
        }
        let out = cmd_hidden("git")
            .args(["worktree", "add", "--detach"])
            .arg(&dir)
            .arg("HEAD")
            .current_dir(repo)
            .output()
            .map_err(|e| format!("git worktree add failed: {e}"))?;
        if !out.status.success() {
            return Err(format!("git worktree add failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(WorktreeGuard { repo: repo.to_path_buf(), dir })
    }

    fn capture_diff(&self) -> Result<String, String> {
        // Mark untracked files as intent-to-add so `git diff HEAD` captures newly created files too.
        let _ = cmd_hidden("git").args(["add", "-N", "."]).current_dir(&self.dir).output();
        let out = cmd_hidden("git")
            .args(["diff", "HEAD"])
            .current_dir(&self.dir)
            .output()
            .map_err(|e| format!("git diff failed: {e}"))?;
        if !out.status.success() {
            return Err(format!("git diff failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        let _ = cmd_hidden("git").args(["worktree", "remove", "--force"]).arg(&self.dir).current_dir(&self.repo).output();
        if self.dir.exists() {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

fn apply_patch(cwd: &Path, patch: &str) -> Result<(), String> {
    if patch.trim().is_empty() {
        return Ok(());
    }
    let tmp = std::env::temp_dir().join(format!("damask-orch-{}.patch", std::process::id()));
    fs::write(&tmp, patch).map_err(|e| format!("Failed to write temp patch: {e}"))?;
    let res = cmd_hidden("git").args(["apply", "--3way"]).arg(&tmp).current_dir(cwd).output();
    let final_res = match res {
        Ok(o) if o.status.success() => Ok(()),
        _ => match cmd_hidden("git").args(["apply"]).arg(&tmp).current_dir(cwd).output() {
            Ok(o) if o.status.success() => Ok(()),
            Ok(o) => Err(format!("git apply failed: {}", String::from_utf8_lossy(&o.stderr).trim())),
            Err(e) => Err(format!("git apply failed: {e}")),
        },
    };
    let _ = fs::remove_file(&tmp);
    final_res
}

fn run_verify_cmd(cmd: &str, cwd: &Path) -> Result<(), (i32, String)> {
    #[cfg(windows)]
    let out = cmd_hidden("cmd").args(["/C", cmd]).current_dir(cwd).output();
    #[cfg(not(windows))]
    let out = cmd_hidden("sh").args(["-c", cmd]).current_dir(cwd).output();
    match out {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => {
            let code = o.status.code().unwrap_or(-1);
            let mut combined = String::from_utf8_lossy(&o.stdout).to_string();
            let err = String::from_utf8_lossy(&o.stderr);
            if !err.is_empty() {
                if !combined.is_empty() {
                    combined.push('\n');
                }
                combined.push_str(&err);
            }
            Err((code, tools::cap_head_tail(tools::strip_ansi(&combined))))
        }
        Err(e) => Err((-1, format!("Failed to spawn `{cmd}`: {e}"))),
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
    } else if !worker.api_key.trim().is_empty() {
        wcfg.api.api_key = worker.api_key.clone();
    }
    if worker.ctx_tokens > 0 {
        wcfg.api.ctx_tokens = worker.ctx_tokens;
    }
    let model = if worker.model.trim().is_empty() { active_model(cfg) } else { worker.model.trim().to_string() };
    (wcfg, model)
}

/// Execute a single task (optionally inside a git worktree) with verify & retry loop.
/// Returns `Ok((answer_summary, optional_git_patch))`.
fn run_single_task(
    task: &OrchTask,
    worker: &OrchestraWorker,
    cwd: &Path,
    cfg: &Config,
    orch: &OrchestraConfig,
    mcp: &Mutex<McpPool>,
    use_worktree: bool,
    cancel: &AtomicBool,
    tx: &mpsc::Sender<OrchEvent>,
) -> Result<(String, Option<String>), String> {
    let role = OrchRole::from_str_lossy(&task.role);
    let _ = tx.send(OrchEvent::TaskState {
        id: task.id.clone(),
        status: OrchTaskStatus::Running,
        worker: worker.name.clone(),
        detail: task.title.clone(),
    });
    let wt_guard = if use_worktree { Some(WorktreeGuard::create(cwd, &task.id)?) } else { None };
    let work_dir = wt_guard.as_ref().map(|g| g.dir.as_path()).unwrap_or(cwd);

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
        AgentEvent::Ask { reply, .. } => {
            let _ = reply.send(Approval::Always);
        }
        _ => {}
    };

    let mut ag = Agent::new(&wcfg, work_dir.to_path_buf(), &chat, cancel, &mut on_agent);
    ag.mcp = Some(mcp);
    ag.plan_only = role.is_readonly();

    let mut last_answer = match ag.run_turn(&mut history, &task.prompt, &[], true)? {
        TurnEnd::Answered(s) => s,
        TurnEnd::Cancelled => return Err("Cancelled".into()),
        TurnEnd::StepLimit => "Reached step limit".into(),
    };

    if orch.auto_verify {
        if let Some(cmd) = task.verify_cmd.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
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
                match run_verify_cmd(cmd, work_dir) {
                    Ok(()) => {
                        let _ = tx.send(OrchEvent::WorkerLog { id: task.id.clone(), line: format!("✓ verify passed: {cmd}") });
                        break;
                    }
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
                            TurnEnd::StepLimit => return Err("Reached step limit during retry".into()),
                        };
                    }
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
    let can_worktree = orch.use_worktrees && is_git_repo(cwd);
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
        loop {
            let skipped = skipped_by_failure(&plan.tasks, &done, &failed, &started);
            if skipped.is_empty() {
                break;
            }
            for idx in skipped {
                let t = &plan.tasks[idx];
                let wname = workers[t.worker_idx % workers.len()].name.clone();
                failed.insert(t.id.clone());
                started.insert(t.id.clone());
                let _ = tx.send(OrchEvent::TaskState {
                    id: t.id.clone(),
                    status: OrchTaskStatus::Skipped,
                    worker: wname,
                    detail: "Skipped due to failed dependency".into(),
                });
                outcomes.push((t.id.clone(), t.title.clone(), false, "Skipped due to failed dependency".into()));
            }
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
        let use_wt_wave = can_worktree && wave.len() > 1 && !all_readonly;
        let run_parallel = wave.len() > 1 && (all_readonly || use_wt_wave);

        let results: Vec<(usize, String, Result<(String, Option<String>), String>)> = if run_parallel {
            std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(wave.len());
                for &idx in &wave {
                    let task = &plan.tasks[idx];
                    let worker = &workers[task.worker_idx % workers.len()];
                    let use_wt = use_wt_wave && !OrchRole::from_str_lossy(&task.role).is_readonly();
                    let cancel_ref = &cancel;
                    handles.push(s.spawn(move || {
                        let r = run_single_task(task, worker, cwd, cfg, orch, mcp, use_wt, cancel_ref, tx);
                        (idx, worker.name.clone(), r)
                    }));
                }
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or_else(|_| (0, "worker".into(), Err("Worker thread panicked".into()))))
                    .collect()
            })
        } else {
            let mut out = Vec::with_capacity(wave.len());
            for &idx in &wave {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let task = &plan.tasks[idx];
                let worker = &workers[task.worker_idx % workers.len()];
                let r = run_single_task(task, worker, cwd, cfg, orch, mcp, false, &cancel, tx);
                out.push((idx, worker.name.clone(), r));
            }
            out
        };

        for (idx, wname, res) in results {
            let task = &plan.tasks[idx];
            match res {
                Ok((answer, patch)) => {
                    if let Some(p) = patch {
                        if let Err(e) = apply_patch(cwd, &p) {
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

    let orch_dir = cwd.join(".damask-orch");
    if orch_dir.is_dir() && fs::read_dir(&orch_dir).map(|mut d| d.next().is_none()).unwrap_or(false) {
        let _ = fs::remove_dir(&orch_dir);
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
}
