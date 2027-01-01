use crate::file_rules::{FileRule, FileRules};
use crate::paths::PathExt;
use crate::rules::{CommandRule, RuleAction};
use crate::sandbox::{SandboxExtra, SandboxMode};
use anyhow::{bail, Context, Result};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ValueEnum, Default)]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum PermissionMode {
    /// Reads files, and changes and runs nothing. The apps do not offer it, but it still works, as
    /// for planning, for administrators and in the GitHub Action.
    #[value(hide = true)]
    ReadOnly,
    /// Changes files in the workspace and runs commands, without asking.
    #[default]
    // `yolo` is an old name for the same behavior, still found in config files.
    #[serde(alias = "yolo", alias = "auto")]
    #[value(name = "auto", alias = "workspace-write")]
    WorkspaceWrite,
    /// Changes files in the workspace without asking, and asks before everything else, such as a
    /// command.
    AcceptEdits,
    /// Asks before each change and command.
    #[serde(alias = "manual")]
    #[value(name = "manual", alias = "interactive")]
    Interactive,
}

impl PermissionMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::WorkspaceWrite => "workspace-write",
            Self::AcceptEdits => "accept-edits",
            Self::Interactive => "interactive",
        }
    }

    /// Plain-language mode name shared across CLI/TUI, ACP editors, and Desktop (`6h`).
    pub fn label(&self) -> &'static str {
        match self {
            Self::ReadOnly => "Read only",
            Self::Interactive => "Manual",
            Self::AcceptEdits => "Accept edits",
            Self::WorkspaceWrite => "Auto",
        }
    }

    /// The mode of this name, as in the settings. `auto` and `manual` are what the apps call two of
    /// them.
    pub fn named(name: &str) -> Option<Self> {
        <Self as ValueEnum>::from_str(name, false).ok()
    }

    /// Whether this one asks before a command.
    pub fn asks_before_commands(&self) -> bool {
        matches!(self, Self::Interactive | Self::AcceptEdits)
    }

    /// Whether this one lets the agent do less without asking.
    pub fn is_stricter_than(&self, other: Self) -> bool {
        let freedom = |mode| match mode {
            Self::ReadOnly => 0,
            Self::Interactive => 1,
            Self::AcceptEdits => 2,
            Self::WorkspaceWrite => 3,
        };
        freedom(*self) < freedom(other)
    }
}

#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ActionKind {
    ReadFile(PathBuf),
    WriteFile(PathBuf),
    ShellCommand(String),
    /// A side-effecting tool implemented outside the harness (MCP server, webhook, SDK host).
    ExternalTool(String),
}

pub trait ApprovalHandler: Send + Sync {
    fn confirm(&self, action_summary: &str) -> bool;

    /// The same, for those who can also answer that a command is always allowed.
    fn decide(&self, action_summary: &str) -> ApprovalDecision {
        if self.confirm(action_summary) {
            ApprovalDecision::AllowOnce
        } else {
            ApprovalDecision::Deny
        }
    }

    /// The same, where the administrator wants the user to decide, and not a hook of theirs.
    fn decide_in_person(&self, action_summary: &str) -> ApprovalDecision {
        self.decide(action_summary)
    }

    /// Whether there is somebody to ask.
    fn can_ask(&self) -> bool {
        true
    }

    /// Whether [`Self::ask`] reaches somebody. Only then does the model get a tool for questions.
    fn can_answer(&self) -> bool {
        false
    }

    /// Asks the user to decide something for the model. Returns one of the options, or what the
    /// user wrote instead. `None` if they gave no answer.
    fn ask(&self, _question: &Question) -> Option<String> {
        None
    }

    /// Whether the user can answer in their own words, and not only choose an option.
    fn takes_own_words(&self) -> bool {
        true
    }

    /// Whether Kestrel opens the page of a question, on the computer where it runs. A program that
    /// shows questions itself opens [`Question::url`] for its user.
    fn opens_pages(&self) -> bool {
        true
    }
}

/// Something that the model, or an MCP server, wants to know from the user.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Question {
    pub text: String,
    /// Answers to choose from.
    pub options: Vec<String>,
    /// The MCP server that asks. Without one, it is the model.
    pub server: Option<String>,
    /// A page that the user is asked to open. Only open it if they choose to.
    pub url: Option<String>,
    /// Whether the user is meant to type the answer. What they type then never stands for an option.
    pub(crate) is_typed: bool,
}

impl Question {
    pub fn new(text: impl Into<String>, options: Vec<String>) -> Self {
        Self {
            text: text.into(),
            options,
            server: None,
            url: None,
            is_typed: false,
        }
    }

    /// What to type for an option, counted from 0.
    pub(crate) fn key(&self, option: usize) -> String {
        match self.is_typed {
            true => format!("/{}", option + 1),
            false => (option + 1).to_string(),
        }
    }

    /// The answer that this input stands for: the key of an option, or the user's own words.
    pub(crate) fn answer(&self, input: &str) -> Option<String> {
        let input = input.trim();
        let number = (0..self.options.len()).find(|n| self.key(*n) == input);
        let option = number.and_then(|n| self.options.get(n)).cloned();
        option.or_else(|| (!input.is_empty()).then(|| input.to_string()))
    }
}

/// Answers questions of the model with a function. Everything else is up to another handler.
pub struct AnswerHandler {
    approval: Arc<dyn ApprovalHandler>,
    answer: Box<AnswerFn>,
}

type AnswerFn = dyn Fn(&Question) -> Option<String> + Send + Sync;

impl AnswerHandler {
    /// `answer` returns one of the options, other words, or `None` for no answer.
    pub fn new(
        approval: Arc<dyn ApprovalHandler>,
        answer: impl Fn(&Question) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            approval,
            answer: Box::new(answer),
        }
    }
}

thread_local! {
    static WAITED: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// How long this thread has waited for answers of the user so far.
pub(crate) fn waited_for_user() -> Duration {
    WAITED.get()
}

/// Measures how long the user takes to answer, which is not the time of the tool that asks.
pub(crate) struct TimedApproval(pub Arc<dyn ApprovalHandler>);

impl TimedApproval {
    fn timed<R>(&self, ask: impl FnOnce(&dyn ApprovalHandler) -> R) -> R {
        let (before, start) = (WAITED.get(), Instant::now());
        let answer = ask(&*self.0);
        // Not added to what is there now, as there can be another one of these inside.
        WAITED.set(before + start.elapsed());
        answer
    }
}

impl ApprovalHandler for TimedApproval {
    fn confirm(&self, action_summary: &str) -> bool {
        self.timed(|user| user.confirm(action_summary))
    }

    fn decide(&self, action_summary: &str) -> ApprovalDecision {
        self.timed(|user| user.decide(action_summary))
    }

    fn decide_in_person(&self, action_summary: &str) -> ApprovalDecision {
        self.timed(|user| user.decide_in_person(action_summary))
    }

    fn ask(&self, question: &Question) -> Option<String> {
        self.timed(|user| user.ask(question))
    }

    fn can_ask(&self) -> bool {
        self.0.can_ask()
    }

    fn can_answer(&self) -> bool {
        self.0.can_answer()
    }

    fn takes_own_words(&self) -> bool {
        self.0.takes_own_words()
    }

    fn opens_pages(&self) -> bool {
        self.0.opens_pages()
    }
}

impl ApprovalHandler for AnswerHandler {
    fn confirm(&self, action_summary: &str) -> bool {
        self.approval.confirm(action_summary)
    }

    fn decide(&self, action_summary: &str) -> ApprovalDecision {
        self.approval.decide(action_summary)
    }

    fn can_ask(&self) -> bool {
        self.approval.can_ask()
    }

    fn can_answer(&self) -> bool {
        true
    }

    fn ask(&self, question: &Question) -> Option<String> {
        let answer = (self.answer)(question)?;
        let answer = answer.trim();
        (!answer.is_empty()).then(|| answer.to_string())
    }

    fn opens_pages(&self) -> bool {
        false
    }
}

#[derive(Debug, Default)]
pub struct AutoApprovalHandler {
    pub allow: bool,
}

impl ApprovalHandler for AutoApprovalHandler {
    fn confirm(&self, _action_summary: &str) -> bool {
        self.allow
    }

    fn can_ask(&self) -> bool {
        self.allow
    }
}

#[derive(Debug, Default)]
pub struct StdinApprovalHandler {
    always_allowed: Mutex<HashSet<String>>,
}

impl StdinApprovalHandler {
    fn meaning(answer: &str, can_save: bool) -> ApprovalDecision {
        let trimmed = answer.trim();
        // Several lines were pasted. That is no yes, whatever is in them.
        if answer.trim_end().contains('\n') {
            return ApprovalDecision::DenyWithNote(trimmed.to_string());
        }
        let lower = trimmed.to_ascii_lowercase();
        match lower.as_str() {
            "y" | "yes" => ApprovalDecision::AllowOnce,
            "a" | "allow" | "always" => ApprovalDecision::AlwaysAllowCategory,
            "s" | "save" if can_save => ApprovalDecision::AlwaysSave,
            "" | "n" | "no" | "s" | "save" => ApprovalDecision::Deny,
            _ => {
                // Allow denying with an explanation (`6b`), e.g. "no, use pnpm" or "use pnpm instead".
                let note = trimmed
                    .strip_prefix("no,")
                    .or_else(|| trimmed.strip_prefix("No,"))
                    .or_else(|| trimmed.strip_prefix("NO,"))
                    .or_else(|| trimmed.strip_prefix("no:"))
                    .or_else(|| trimmed.strip_prefix("No:"))
                    .or_else(|| trimmed.strip_prefix("no "))
                    .or_else(|| trimmed.strip_prefix("No "))
                    .or_else(|| trimmed.strip_prefix("n,"))
                    .or_else(|| trimmed.strip_prefix("n:"))
                    .or_else(|| trimmed.strip_prefix("n "))
                    .unwrap_or(trimmed)
                    .trim();
                if note.len() <= 1 {
                    ApprovalDecision::Deny
                } else {
                    ApprovalDecision::DenyWithNote(note.to_string())
                }
            }
        }
    }

    /// Waits for a line of input. `None` if there is none, or if the turn is stopped.
    fn read_line() -> Option<String> {
        let _ = io::stderr().flush();
        let _reading = crate::process::TERMINAL_INPUT.lock().unwrap();
        #[cfg(unix)]
        if io::IsTerminal::is_terminal(&io::stdin()) {
            while !crate::process::line_ready(std::time::Duration::from_millis(100)) {
                if crate::turn::stopped() {
                    return None;
                }
            }
        }
        // All that was pasted, so that its first line alone allows nothing.
        let answer = crate::input::read_message().ok()?;
        crate::notify::seen();
        Some(answer.unwrap_or_default())
    }
}

impl ApprovalHandler for StdinApprovalHandler {
    fn can_answer(&self) -> bool {
        self.can_ask()
    }

    fn ask(&self, question: &Question) -> Option<String> {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        let _asking = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let _hold = crate::status::hold();
        eprintln!("[question] {}", question.text.replace('\n', "\n    "));
        for (n, option) in question.options.iter().enumerate() {
            eprintln!("    {}. {option}", question.key(n));
        }
        match question.is_typed {
            true => eprint!(
                "Type your answer, or /1 and so on for one of these, or only Enter for no answer: "
            ),
            false => eprint!("Type a number or your own answer, or only Enter for no answer: "),
        }
        crate::notify::tell("Kestrel has a question for you");
        question.answer(&Self::read_line()?)
    }

    fn can_ask(&self) -> bool {
        crate::process::stdin_is_terminal()
    }

    fn confirm(&self, action_summary: &str) -> bool {
        self.decide(action_summary).is_allowed()
    }

    fn decide(&self, action_summary: &str) -> ApprovalDecision {
        let category = ChannelApprovalHandler::category_for_summary(action_summary);
        if self.always_allowed.lock().unwrap().contains(&category) {
            return ApprovalDecision::AllowOnce;
        }
        let can_save = ChannelApprovalHandler::save_label(action_summary).is_some();
        let _hold = crate::status::hold();
        // Later lines are indented, so that they cannot pass for a prompt of their own.
        let shown = visible(action_summary).replace('\n', "\n    ");
        let what = ChannelApprovalHandler::always_label(action_summary);
        // The same letters as in the terminal app.
        let save = match can_save {
            true if action_summary.starts_with(WEBSITE) => ", [s]ave for all projects",
            true => ", [s]ave for this project",
            false => "",
        };
        eprint!(
            "[approval] Allow {shown}? ([y]es, [a]llow {what} in this session{save}, [N]o or type what to do instead): "
        );
        crate::notify::tell("Kestrel needs your approval");
        if let Some(line) = Self::read_line() {
            let decision = Self::meaning(&line, can_save);
            if decision == ApprovalDecision::AlwaysAllowCategory {
                self.always_allowed.lock().unwrap().insert(category);
                return ApprovalDecision::AllowOnce;
            }
            return decision;
        }
        ApprovalDecision::Deny
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ApprovalDecision {
    AllowOnce,
    AlwaysAllowCategory,
    /// Allow it from now on, also in later sessions: a command in this project, or a website.
    AlwaysSave,
    Deny,
    /// Deny the requested action and tell the model what to do instead (`6b`).
    DenyWithNote(String),
}

impl ApprovalDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(
            self,
            Self::AllowOnce | Self::AlwaysAllowCategory | Self::AlwaysSave
        )
    }

    pub fn denial_note(&self) -> Option<&str> {
        match self {
            Self::DenyWithNote(note) => {
                let trimmed = note.trim();
                (!trimmed.is_empty()).then_some(trimmed)
            }
            _ => None,
        }
    }
}

fn denial_error(prefix: impl std::fmt::Display, decision: &ApprovalDecision) -> anyhow::Error {
    match decision.denial_note() {
        Some(note) => anyhow::anyhow!("{prefix}. The user said: {note}"),
        None => anyhow::anyhow!("{prefix}"),
    }
}

/// A question to the user, which waits for an answer in `reply_tx`.
#[non_exhaustive]
pub struct ApprovalRequest {
    pub action_summary: String,
    pub reply_tx: mpsc::Sender<ApprovalDecision>,
}

impl ApprovalRequest {
    pub fn new(
        action_summary: impl Into<String>,
        reply_tx: mpsc::Sender<ApprovalDecision>,
    ) -> Self {
        Self {
            action_summary: action_summary.into(),
            reply_tx,
        }
    }

    /// Whether the user can answer that it is allowed from now on.
    pub fn can_be_saved(&self) -> bool {
        ChannelApprovalHandler::save_label(&self.action_summary).is_some()
    }
}

/// A question of the model to the user, which waits for an answer in `reply_tx`.
#[non_exhaustive]
pub struct QuestionRequest {
    pub question: Question,
    pub reply_tx: mpsc::Sender<Option<String>>,
}

/// How the question about a command starts.
pub(crate) const COMMAND: &str = "run command ";

impl Need {
    /// For the model, about a background command that ended or cannot work.
    pub(crate) fn advice(self) -> &'static str {
        match self {
            Self::Network => {
                "it had no network, which may be why it failed. If it needs one, start it again with \
                 `network: true`; the user may be asked"
            }
            Self::Ports => {
                "it could not open a port, for which it needs the network. Start it again with `network: \
                 true`; the user may be asked. They can also allow ports of this computer for all commands, \
                 with `sandbox_localhost = true` in the settings"
            }
        }
    }
}

/// What a command gets when it runs again because it did not work without.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// The internet, and everything else that is a network.
    Network,
    /// Ports on this computer only. See [`SandboxExtra::localhost`].
    Ports,
}

const WITH_NETWORK: &str = " with network access";

/// Follows a command that wants to open a port.
const WITH_PORTS: &str = " with access to ports on this computer\nIt can then also reach other programs here, such as a \
                          database, but not the internet.";

/// The question about a command that gets a network.
fn network_question(command: &str) -> String {
    format!(
        "{COMMAND}`{command}`{WITH_NETWORK}\nIt can then send anywhere what it can read, and load and run programs."
    )
}

/// What follows the question about a command that runs again. It is not a part of what "always
/// allow" remembers, so that this also counts when the model asks for the network itself.
const WITHOUT_NETWORK: &str = "\nIt failed without, and would run again.";

/// Websites about programming that `web_fetch` reads without asking, if [`known_websites`] is on.
/// Only those whose owners do not show to others which addresses were asked for.
///
/// [`known_websites`]: crate::config::HarnessConfig::known_websites
pub const KNOWN_WEBSITES: &[&str] = &[
    "crates.io",
    "developer.apple.com",
    "developer.mozilla.org",
    "doc.rust-lang.org",
    "docs.github.com",
    "docs.npmjs.com",
    "docs.python.org",
    "docs.rs",
    "github.com",
    "go.dev",
    "learn.microsoft.com",
    "nextjs.org",
    "nodejs.org",
    "pkg.go.dev",
    "pnpm.io",
    "pypi.org",
    "raw.githubusercontent.com",
    "react.dev",
    "registry.npmjs.org",
    "vite.dev",
    "www.npmjs.com",
    "www.typescriptlang.org",
];

/// Whether this is an encrypted page of a known website. What follows a `?` can carry any text, so
/// such an address is asked about as usual.
fn is_known_page(host: &str, url: &str) -> bool {
    KNOWN_WEBSITES.contains(&host) && url.starts_with("https://") && !url.contains('?')
}

/// How the question about a website starts. Its name follows, and the address on the next line.
const WEBSITE: &str = "open the website ";

/// Comes between the name of a tool from elsewhere and what it is called with.
pub(crate) const TOOL_ARGUMENTS: &str = "\nwith ";

/// Non-stdin channel-based approval handler used by interactive UIs (such as the `ratatui` TUI)
/// to display a modal confirmation dialog without blocking or corrupting raw terminal mode.
pub struct ChannelApprovalHandler {
    req_tx: Mutex<mpsc::Sender<ApprovalRequest>>,
    questions: Option<Mutex<mpsc::Sender<QuestionRequest>>>,
    always_allowed: Mutex<HashSet<String>>,
}

impl ChannelApprovalHandler {
    pub fn new(req_tx: mpsc::Sender<ApprovalRequest>) -> Self {
        Self {
            req_tx: Mutex::new(req_tx),
            questions: None,
            always_allowed: Mutex::new(HashSet::new()),
        }
    }

    /// Sends questions of the model here. Without this, it cannot ask any.
    pub fn with_questions(mut self, questions: mpsc::Sender<QuestionRequest>) -> Self {
        self.questions = Some(Mutex::new(questions));
        self
    }

    /// "Always allow" category. A command, a skill and a tool from elsewhere each have their own, so
    /// approving one never approves the others. For a tool it does not matter what it is called with.
    pub fn category_for_summary(summary: &str) -> String {
        if summary.starts_with("use external tool ") {
            return summary
                .split(TOOL_ARGUMENTS)
                .next()
                .unwrap_or(summary)
                .to_string();
        }
        if summary.starts_with("check edited code ") {
            return "check edited code".to_string();
        }
        if summary.starts_with(WEBSITE) {
            return summary.lines().next().unwrap_or(summary).to_string();
        }
        if summary.starts_with(COMMAND) || summary.starts_with("load skill ") {
            let what = summary.strip_suffix(WITHOUT_NETWORK).unwrap_or(summary);
            return what.to_string();
        }
        summary
            .split_whitespace()
            .next()
            .unwrap_or("action")
            .to_ascii_lowercase()
    }

    /// What "always allow" would allow, for the user.
    pub fn always_label(summary: &str) -> &'static str {
        if summary.starts_with(COMMAND) {
            "this exact command"
        } else if summary.starts_with(WEBSITE) {
            "this website"
        } else if summary.starts_with("use external tool ") {
            "this tool"
        } else if summary.starts_with("check edited code ") {
            "automatic code checks"
        } else if summary.starts_with("load skill ") {
            "this skill"
        } else if summary.starts_with("write ") {
            "all file changes"
        } else {
            "this"
        }
    }

    /// What `AlwaysSave` would allow, for the user. `None` if it cannot be saved.
    pub fn save_label(summary: &str) -> Option<&'static str> {
        let what = summary.strip_suffix(WITHOUT_NETWORK).unwrap_or(summary);
        if summary.starts_with(COMMAND) && what.ends_with(WITH_PORTS) {
            // A rule would be about the whole network, and the setting about all commands.
            None
        } else if summary.starts_with(COMMAND) {
            Some("this exact command in this project")
        } else if summary.starts_with(WEBSITE) {
            Some("this website in all projects")
        } else {
            None
        }
    }
}

impl ApprovalHandler for ChannelApprovalHandler {
    fn can_answer(&self) -> bool {
        self.questions.is_some()
    }

    fn ask(&self, question: &Question) -> Option<String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        let question = question.clone();
        let request = QuestionRequest { question, reply_tx };
        let questions = self.questions.as_ref()?;
        questions.lock().unwrap().send(request).ok()?;
        crate::turn::receive(&reply_rx, None)?
    }

    fn confirm(&self, action_summary: &str) -> bool {
        self.decide(action_summary).is_allowed()
    }

    fn decide(&self, action_summary: &str) -> ApprovalDecision {
        let cat = Self::category_for_summary(action_summary);
        if self.always_allowed.lock().unwrap().contains(&cat) {
            return ApprovalDecision::AllowOnce;
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        let req = ApprovalRequest {
            action_summary: visible(action_summary),
            reply_tx,
        };
        if self.req_tx.lock().unwrap().send(req).is_err() {
            return ApprovalDecision::Deny;
        }
        match crate::turn::receive(&reply_rx, None) {
            Some(ApprovalDecision::AlwaysAllowCategory) => {
                self.always_allowed.lock().unwrap().insert(cat);
                ApprovalDecision::AllowOnce
            }
            Some(decision) => decision,
            None => ApprovalDecision::Deny,
        }
    }
}

#[derive(Clone)]
#[non_exhaustive]
pub struct WorkspacePolicy {
    pub workspace_root: PathBuf,
    pub canonical_root: PathBuf,
    /// Folders outside of the project that are worked in as well, without links. See
    /// [`Self::add_folder`].
    pub folders: Vec<PathBuf>,
    /// Subset of [`Self::folders`] added via [`Self::use_config`] so live reloads remove stale
    /// config folders without dropping runtime folders added explicitly via `/add-dir`.
    config_folders: Vec<PathBuf>,
    pub mode: PermissionMode,
    pub sandbox_mode: SandboxMode,
    pub sandbox_passthrough_env: Vec<String>,
    pub sandbox_extra: SandboxExtra,
    pub approval: Arc<dyn ApprovalHandler>,
    pub rules: Arc<RwLock<Vec<CommandRule>>>,
    /// The settings file that new rules and websites are saved in.
    pub rules_file: Option<PathBuf>,
    /// Files to leave alone. See [`Self::add_file_rule`].
    pub(crate) file_rules: FileRules,
    /// Websites that may be opened without asking, such as `docs.rs`, `*.python.org` or `*`.
    pub web_hosts: Arc<RwLock<Vec<String>>>,
    /// Whether [`KNOWN_WEBSITES`] can be read without asking.
    pub known_websites: bool,
    /// Held during a question about a website, so that the answer counts for others that wait, and
    /// during one about running a command again, as several commands can fail at the same time.
    pub(crate) asking: Arc<Mutex<()>>,
    /// Commands that the user did not want to run again with a network, so they are not asked twice.
    kept_offline: Arc<Mutex<HashSet<String>>>,
    /// Workspace trust policy used to gate automatic built-in compile checks in `interactive` mode.
    pub(crate) trust: crate::trust::WorkspaceTrust,
    /// Root path evaluated against `trust` (equals `canonical_root`, or parent root for worktrees).
    pub(crate) trust_root: PathBuf,
    /// Session-scoped decision for built-in post-edit compile checks in untrusted `interactive` sessions.
    pub(crate) builtin_check_decision: Arc<Mutex<Option<bool>>>,
    /// What the user should know about the settings, and was not told yet.
    pub(crate) notes: Vec<String>,
    /// Config-sourced notes from the most recent [`Self::use_config`] call so reloads don't duplicate them.
    config_notes: Vec<String>,
}

impl WorkspacePolicy {
    pub fn new(workspace_root: PathBuf, mode: PermissionMode) -> Result<Self> {
        let canonical_root = workspace_root.canonical().with_context(|| {
            format!(
                "failed to canonicalize workspace {}",
                workspace_root.display()
            )
        })?;
        Ok(Self {
            workspace_root,
            trust_root: canonical_root.clone(),
            canonical_root,
            folders: Vec::new(),
            config_folders: Vec::new(),
            mode,
            sandbox_mode: SandboxMode::Auto,
            sandbox_passthrough_env: Vec::new(),
            sandbox_extra: SandboxExtra::default(),
            approval: Arc::new(StdinApprovalHandler::default()),
            rules: Default::default(),
            rules_file: None,
            file_rules: FileRules::managed(),
            web_hosts: Default::default(),
            known_websites: false,
            asking: Default::default(),
            kept_offline: Default::default(),
            trust: crate::trust::WorkspaceTrust::default(),
            builtin_check_decision: Default::default(),
            notes: Vec::new(),
            config_notes: Vec::new(),
        })
    }

    /// Creates a child policy for an isolated Git worktree while preserving parent trust,
    /// approval handlers, rules, and sandbox settings.
    pub(crate) fn for_worktree(&self, child_root: PathBuf) -> Result<Self> {
        let mut child = Self::new(child_root, self.mode)?;
        child.sandbox_mode = self.sandbox_mode;
        child.sandbox_passthrough_env = self.sandbox_passthrough_env.clone();
        child.sandbox_extra = self.sandbox_extra.clone();
        child.approval = self.approval.clone();
        child.rules = self.rules.clone();
        child.rules_file = self.rules_file.clone();
        child.file_rules = self.file_rules.clone();
        child.web_hosts = self.web_hosts.clone();
        child.known_websites = self.known_websites;
        child.asking = self.asking.clone();
        child.kept_offline = self.kept_offline.clone();
        child.trust = self.trust.clone();
        child.trust_root = self.trust_root.clone();
        child.builtin_check_decision = self.builtin_check_decision.clone();
        Ok(child)
    }

    pub fn with_trust(mut self, trust: crate::trust::WorkspaceTrust) -> Self {
        self.trust = trust;
        self
    }

    pub fn is_workspace_trusted(&self) -> bool {
        self.trust.is_trusted(&self.trust_root)
    }

    /// The project, and the other folders that are worked in.
    pub fn roots(&self) -> impl Iterator<Item = &Path> {
        std::iter::once(&self.canonical_root)
            .chain(&self.folders)
            .map(PathBuf::as_path)
    }

    /// The one of [`Self::roots`] that a file is in. The innermost, if one is inside of another.
    pub fn root_of(&self, path: &Path) -> Option<&Path> {
        self.roots()
            .filter(|root| path.starts_with(root))
            .max_by_key(|root| root.components().count())
    }

    /// Lets the session work in another folder too, with the same permissions as in the project.
    /// Its settings, hooks, skills and plugins are not used. Returns where it really is. A path is
    /// relative to the project, or starts with `~`.
    pub fn add_folder(&mut self, folder: &Path) -> Result<PathBuf> {
        let home = dirs::home_dir();
        let path = match (folder.strip_prefix("~"), &home) {
            (Ok(rest), Some(home)) => home.join(rest),
            _ => self.workspace_root.join(folder),
        };
        let shown = folder.display();
        let real = path
            .canonical()
            .with_context(|| format!("there is no folder {shown}"))?;
        if !real.is_dir() {
            bail!("{shown} is not a folder");
        }
        let home = home.and_then(|home| home.canonical().ok());
        if home.is_some_and(|home| home.starts_with(&real)) {
            bail!("{shown} holds all of your files, so it cannot be added. Name a folder in it");
        }
        // Commands could then use the keys, and change who may sign in.
        let keys = crate::sandbox::key_folders();
        if keys.iter().any(|keys| real.starts_with(keys)) {
            bail!("{shown} is for keys, so it cannot be added");
        }
        if !self.roots().any(|root| real.starts_with(root)) {
            crate::secrets::look_in_too(&self.canonical_root, &real);
            self.folders.push(real.clone());
        }
        Ok(real)
    }

    /// Keeps the agent, with its subagents and commands, from reading or changing some files.
    pub fn add_file_rule(&mut self, rule: &FileRule) {
        self.file_rules.add(rule);
    }

    /// The rules for files, with those of the administrator.
    pub fn file_rules(&self) -> impl Iterator<Item = &FileRule> {
        self.file_rules.iter()
    }

    /// Fails if a rule keeps the agent from reading a file, or from changing it with `to_change`.
    /// `path` is where the file really is.
    pub(crate) fn check_file(&self, path: &Path, to_change: bool) -> Result<()> {
        if self.file_rules.is_empty() {
            return Ok(());
        }
        let root = self.root_of(path).unwrap_or(&self.canonical_root);
        let inside = path.strip_prefix(root).unwrap_or(path);
        let why = self.file_rules.refusal(inside, path.is_dir(), to_change);
        why.map_or(Ok(()), |why| Err(anyhow::anyhow!(why)))
    }

    /// Whether the agent may see what is in a file or folder that was found in the project.
    pub(crate) fn can_read(&self, path: &Path) -> bool {
        self.check_file(path, false).is_ok()
    }

    /// Without a sandbox that keeps a command from these files, at least one that names them does not
    /// run.
    fn check_files_in(&self, command: &str, cwd: &Path) -> Result<()> {
        let is_kept = crate::sandbox::is_enforced(self.sandbox_mode) && !cfg!(windows);
        if self.file_rules.is_empty() || is_kept {
            return Ok(());
        }
        let to_change = command_may_mutate(command);
        let ends = |c: char| c.is_whitespace() || "\"'`;|&<>()=,:".contains(c);
        let names = command
            .split(ends)
            .filter(|word| word.contains(['/', '\\', '.']));
        let bases: Vec<&Path> = std::iter::once(cwd).chain(self.roots()).collect();
        for name in names {
            let token = Path::new(name);
            if token.is_absolute() {
                let path = lexical_normalize(token);
                if path.exists() {
                    self.check_file(&path, to_change)?;
                }
                continue;
            }
            for base in &bases {
                let path = lexical_normalize(&base.join(token));
                if path.exists() {
                    self.check_file(&path, to_change)?;
                }
            }
        }
        Ok(())
    }

    /// Validates a target file touched by `worktree_merge` or subagent `auto_merge`.
    pub(crate) fn check_merge_target(&self, path: &Path) -> Result<()> {
        let normalized = lexical_normalize(path);
        if self.root_of(&normalized).is_none() {
            bail!(
                "merge blocked: '{}' resolves outside workspace root '{}'",
                path.display(),
                self.canonical_root.display()
            );
        }
        if self.is_in_git_folder(&normalized) {
            bail!(
                "merge blocked: {} belongs to Git itself",
                normalized.display()
            );
        }
        self.check_file(&normalized, true)?;
        self.check_action(&ActionKind::WriteFile(normalized))
    }

    /// Whether a tool may prepare a change to this file. In interactive mode, `ask_to_write` has to
    /// follow, once it is clear what changes.
    pub fn may_write(&self, path: &Path) -> Result<()> {
        self.check_file(path, true)?;
        if self.mode == PermissionMode::Interactive && !self.is_in_git_folder(path) {
            return Ok(());
        }
        self.check_action(&ActionKind::WriteFile(path.to_path_buf()))
    }

    /// Shows the user the change to a file and asks for permission, in interactive mode. `None`
    /// stands for no file.
    pub fn ask_to_write(&self, path: &Path, new: Option<&str>) -> Result<()> {
        if self.mode != PermissionMode::Interactive {
            return Ok(());
        }
        let old = std::fs::read(path).unwrap_or_default();
        let old = String::from_utf8_lossy(&old);
        let change = match new {
            Some(new) => match crate::notebooks::change_of_cells(path, &old, new) {
                Some((old, new)) => crate::text_diff::between(&old, &new, 400),
                None => crate::text_diff::between(&old, new, 400),
            },
            None => format!("(deletes the file, {} lines)", old.lines().count()),
        };
        let place = path.strip_prefix(&self.canonical_root).unwrap_or(path);
        let decision = self
            .approval
            .decide(&format!("write to {}\n{change}", place.display()));
        if !decision.is_allowed() {
            return Err(denial_error(
                format!("user denied write to {}", path.display()),
                &decision,
            ));
        }
        Ok(())
    }

    /// Puts what the administrator allows in place of a mode or sandbox that goes further.
    pub(crate) fn keep_to_rules(&mut self) {
        let rules = crate::managed::rules();
        self.mode = rules.mode(self.mode);
        self.sandbox_mode = rules.sandbox(self.sandbox_mode);
    }

    /// Takes over what the settings say about folders, commands and websites.
    pub fn use_config(&mut self, config: &crate::config::HarnessConfig) {
        if !self.config_folders.is_empty() {
            let prev = std::mem::take(&mut self.config_folders);
            self.folders.retain(|f| !prev.contains(f));
        }
        if !self.config_notes.is_empty() {
            let prev_notes = std::mem::take(&mut self.config_notes);
            self.notes.retain(|n| !prev_notes.contains(n));
        }
        let everywhere = config.folders.iter().map(|dir| ("folders", Path::new(dir)));
        let here = config.project_folders.iter();
        let here = here.filter(|added| added.project == self.canonical_root);
        let here = here.map(|added| ("project_folders", added.folder.as_path()));
        for (name, folder) in everywhere.chain(here).collect::<Vec<_>>() {
            let before_len = self.folders.len();
            match self.add_folder(folder) {
                Ok(real) => {
                    if self.folders.len() > before_len && !self.config_folders.contains(&real) {
                        self.config_folders.push(real);
                    }
                }
                Err(e) => {
                    let note = format!("`{name}` in the settings: {e:#}");
                    self.config_notes.push(note.clone());
                    self.notes.push(note);
                }
            }
        }
        self.sandbox_passthrough_env = config.sandbox_passthrough_env.clone();
        self.sandbox_extra.writable = config.sandbox_writable.clone();
        self.sandbox_extra.readable = config.sandbox_readable.clone();
        self.sandbox_extra.localhost = config.sandbox_localhost;
        self.sandbox_extra.windows_programs = config.sandbox_windows_programs;
        self.rules = Arc::new(RwLock::new(config.command_rules.clone()));
        for rule in &config.file_rules {
            self.file_rules.add(rule);
        }
        self.web_hosts = Arc::new(RwLock::new(config.web_hosts.clone()));
        self.known_websites = config.known_websites;
        self.rules_file = Some(crate::config::HarnessConfig::default_user_config_path(
            &self.workspace_root,
            false,
        ));
    }

    /// A command as it runs for this workspace, in the sandbox if there is one. Does not ask.
    pub(crate) fn shell(
        &self,
        command: &str,
        dir: &Path,
        network: bool,
    ) -> Result<std::process::Command> {
        crate::sandbox::build_command(
            command,
            dir,
            &self.canonical_root,
            &self.folders,
            self.sandbox_mode,
            &self.sandbox_passthrough_env,
            &self.sandbox_extra,
            network,
            self.file_rules.look(self.roots()),
        )
    }

    /// Whether running this command may put a question to the user.
    pub fn may_ask_about(&self, command: &str, network: bool) -> bool {
        match crate::managed::rules().check_command(command, &self.canonical_root) {
            Err(_) => return false,
            Ok(Some(_)) => return true,
            Ok(None) => {}
        }
        let rules = self.rules.read().unwrap();
        let rule = crate::rules::find(&rules, command, network, &self.canonical_root);
        match rule.map(|rule| rule.action) {
            Some(RuleAction::Ask) => true,
            Some(_) => false,
            None => network || self.mode.asks_before_commands(),
        }
    }

    /// Whether a command may run now. `network` is for one that needs the network, which the
    /// sandbox denies otherwise.
    pub fn check_command(&self, command: &str, network: bool) -> Result<()> {
        self.check_command_in(command, &self.canonical_root, network)
    }

    /// Like [`Self::check_command`], resolving relative path tokens in `command` against `cwd` as
    /// well as the workspace roots.
    pub(crate) fn check_command_in(&self, command: &str, cwd: &Path, network: bool) -> Result<()> {
        if is_catastrophic_shell_command(command) {
            bail!("blocked catastrophic shell command: {command}");
        }
        if self.mode == PermissionMode::ReadOnly {
            bail!("shell command blocked in read-only mode: {command}");
        }
        let managed = crate::managed::rules().check_command(command, &self.canonical_root)?;
        self.check_files_in(command, cwd)?;
        // Without a sandbox, every command has it.
        let network = network && crate::sandbox::is_enforced(self.sandbox_mode);
        let rule = {
            let rules = self.rules.read().unwrap();
            crate::rules::find(&rules, command, network, &self.canonical_root).cloned()
        };
        match rule {
            Some(rule) if rule.action == RuleAction::Deny => {
                bail!("the user's rule `{}` forbids this command", rule.command)
            }
            _ if managed.is_some() => {}
            Some(rule) if rule.action == RuleAction::Allow => return Ok(()),
            None if !network && self.mode == PermissionMode::WorkspaceWrite => return Ok(()),
            _ => {}
        }
        let with = if network { WITH_NETWORK } else { "" };
        if self.mode != PermissionMode::Interactive && !self.approval.can_ask() {
            // The user's own rules cannot change what the administrator wants to be asked about.
            let help = match managed {
                Some(_) => ", as the administrator of this computer has set",
                None => ". The user can allow it beforehand with `kestrel rules add`",
            };
            bail!(
                "running this command{with} needs the user's approval, and nobody can be asked \
                 here{help}"
            );
        }
        let question = match network {
            true => network_question(command),
            false => format!("{COMMAND}`{command}`"),
        };
        let answer = match managed {
            Some(_) => self.approval.decide_in_person(&question),
            None => self.approval.decide(&question),
        };
        match answer {
            ApprovalDecision::AllowOnce | ApprovalDecision::AlwaysAllowCategory => Ok(()),
            ApprovalDecision::AlwaysSave if managed.is_some() => Ok(()),
            ApprovalDecision::AlwaysSave => self.save_rule(command, network),
            other => Err(denial_error(
                format!("user denied shell command: {command}"),
                &other,
            )),
        }
    }

    /// Whether a rule of the user lets this command use the network, so that it has it from the start.
    pub(crate) fn has_network_rule(&self, command: &str) -> bool {
        let rules = self.rules.read().unwrap();
        crate::rules::find(&rules, command, true, &self.canonical_root)
            .is_some_and(|rule| rule.action == RuleAction::Allow)
    }

    /// Whether the user did not want this command to run again with a network.
    pub(crate) fn is_kept_offline(&self, command: &str) -> bool {
        self.kept_offline.lock().unwrap().contains(command)
    }

    /// Asks whether a command that failed for want of a network may run again with one. `None` if
    /// this was not asked, and otherwise what the user said.
    pub(crate) fn may_run_again(&self, command: &str, need: Need) -> Option<Result<()>> {
        if !self.approval.can_ask() {
            return None;
        }
        let _asking = self.asking.lock().unwrap_or_else(|e| e.into_inner());
        let refused = "the user does not want this command to run again with a network";
        if self.is_kept_offline(command) {
            return Some(Err(anyhow::anyhow!(refused)));
        }
        let managed = crate::managed::rules();
        let managed = managed.check_command(command, &self.canonical_root).ok()?;
        {
            let rules = self.rules.read().unwrap();
            let rule = crate::rules::find(&rules, command, true, &self.canonical_root);
            if rule.is_some_and(|rule| rule.action == RuleAction::Deny) {
                return None;
            }
        }
        let question = match need {
            Need::Network => format!("{}{WITHOUT_NETWORK}", network_question(command)),
            Need::Ports => format!("{COMMAND}`{command}`{WITH_PORTS}{WITHOUT_NETWORK}"),
        };
        let answer = match managed {
            Some(_) => self.approval.decide_in_person(&question),
            None => self.approval.decide(&question),
        };
        Some(match answer {
            ApprovalDecision::AlwaysSave if need == Need::Network && managed.is_none() => {
                self.save_rule(command, true)
            }
            answer if answer.is_allowed() => Ok(()),
            other => {
                self.kept_offline.lock().unwrap().insert(command.into());
                Err(denial_error(refused, &other))
            }
        })
    }

    /// Whether the user has allowed this website before, by its name in small letters.
    pub(crate) fn allows_website(&self, host: &str) -> bool {
        if crate::managed::rules().check_website(host).is_err() {
            return false;
        }
        let hosts = self.web_hosts.read().unwrap();
        hosts.iter().any(|allowed| is_website(allowed, host))
    }

    /// Whether a page may be read. Unlike a browser, this runs no programs and sends nothing else, so
    /// known websites need no question.
    pub(crate) fn check_page(&self, host: &str, url: &str) -> Result<()> {
        let name = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
        if self.known_websites && self.mode != PermissionMode::ReadOnly && is_known_page(&name, url)
        {
            return crate::managed::rules().check_website(&name);
        }
        self.check_website(host, url)
    }

    /// Whether a page of this website may be opened. An address can carry text to its website.
    pub(crate) fn check_website(&self, host: &str, url: &str) -> Result<()> {
        // `Docs.RS.` is the same website as `docs.rs`.
        let host = host.strip_suffix('.').unwrap_or(host).to_ascii_lowercase();
        let host = host.as_str();
        if self.mode == PermissionMode::ReadOnly {
            bail!("web pages cannot be opened in read-only mode: {url}");
        }
        crate::managed::rules().check_website(host)?;
        let is_allowed = || self.allows_website(host);
        if is_allowed() {
            return Ok(());
        }
        let _asking = self.asking.lock().unwrap_or_else(|e| e.into_inner());
        if is_allowed() {
            return Ok(());
        }
        if !self.approval.can_ask() {
            bail!(
                "opening {host} needs the user's approval, and nobody can be asked here. The user \
                 can allow it beforehand with `web_hosts = [\"{host}\"]` in their settings"
            );
        }
        match self.approval.decide(&format!("{WEBSITE}{host}\n{url}")) {
            ApprovalDecision::AllowOnce | ApprovalDecision::AlwaysAllowCategory => {}
            ApprovalDecision::AlwaysSave => {
                if let Some(file) = &self.rules_file {
                    crate::config::HarnessConfig::add_web_host(file, host)
                        .context("the website could not be saved, so it was not opened")?;
                }
                self.web_hosts.write().unwrap().push(host.into());
            }
            other => {
                return Err(denial_error(
                    format!("the user does not want {host} to be opened"),
                    &other,
                ))
            }
        }
        Ok(())
    }

    /// Allows this exact command in this project from now on.
    fn save_rule(&self, command: &str, network: bool) -> Result<()> {
        let rule = CommandRule {
            command: command.trim().into(),
            action: RuleAction::Allow,
            network,
            project: Some(self.canonical_root.clone()),
            exact: command.trim().ends_with('*'),
        };
        if let Some(file) = &self.rules_file {
            crate::config::HarnessConfig::add_command_rule(file, &rule)
                .context("the rule could not be saved, so the command was not run")?;
        }
        self.rules.write().unwrap().push(rule);
        Ok(())
    }

    pub fn with_approval(mut self, approval: Arc<dyn ApprovalHandler>) -> Self {
        self.approval = approval;
        self
    }

    /// Resolves a path, which is relative to the project, and verifies that it stays inside of it or
    /// of one of the other folders.
    /// Handles not-yet-created files by canonicalizing the deepest existing ancestor.
    pub fn resolve_workspace_path(&self, raw_path: &str) -> Result<PathBuf> {
        let path = self.place_of(raw_path)?;
        self.check_file(&path, false)?;
        // A rule can also be about the name of a link.
        let named = lexical_normalize(&self.workspace_root.join(raw_path));
        let inside = named.strip_prefix(&self.workspace_root);
        if let Ok(inside) = inside.or_else(|_| named.strip_prefix(&self.canonical_root)) {
            if let Some(why) = self.file_rules.refusal(inside, path.is_dir(), false) {
                bail!(why);
            }
        }
        Ok(path)
    }

    fn place_of(&self, raw_path: &str) -> Result<PathBuf> {
        let p = Path::new(raw_path);
        let joined = if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.workspace_root.join(p)
        };

        let normalized = lexical_normalize(&joined);
        if let Ok(canon) = normalized.canonical() {
            if self.root_of(&canon).is_none() {
                bail!(
                    "path '{}' resolves outside workspace root '{}'",
                    raw_path,
                    self.canonical_root.display()
                );
            }
            return Ok(canon);
        }

        // Walk up until an existing ancestor is found, canonicalize it, and verify confinement.
        let mut remainder = Vec::new();
        let mut cursor = normalized.as_path();
        // Not `exists`, which follows links: writing to a link whose target is missing would create
        // the target, wherever that is.
        while cursor.symlink_metadata().is_err() {
            if let Some(name) = cursor.file_name() {
                remainder.push(name.to_os_string());
            }
            match cursor.parent() {
                Some(parent) => cursor = parent,
                None => bail!("cannot resolve path '{}' inside workspace", raw_path),
            }
        }

        let canon_ancestor = cursor.canonical().with_context(|| {
            format!("'{raw_path}' leads through a link to something that is not there")
        })?;
        if self.root_of(&canon_ancestor).is_none() {
            bail!(
                "path '{}' escapes workspace root '{}'",
                raw_path,
                self.canonical_root.display()
            );
        }

        let mut resolved = canon_ancestor;
        for part in remainder.into_iter().rev() {
            resolved.push(part);
        }
        Ok(resolved)
    }

    /// Whether a path in the workspace is a `.git`, or in one.
    pub(crate) fn is_in_git_folder(&self, path: &Path) -> bool {
        let root = self.root_of(path).unwrap_or(&self.canonical_root);
        let inside = path.strip_prefix(root).unwrap_or(path);
        inside.components().any(|part| {
            let name = part.as_os_str().to_string_lossy();
            // macOS and Windows ignore case, and Windows also what follows here.
            let name = name.split(':').next().unwrap_or_default();
            name.trim_end_matches(['.', ' '])
                .eq_ignore_ascii_case(".git")
        })
    }

    /// Whether a path is a workspace trust-boundary config file (`kestrel.toml`,
    /// `.kestrel/local.toml`, or `.mcp.json`) that can configure hooks, MCP servers, or sandbox
    /// settings on next launch.
    pub(crate) fn is_trust_config(&self, path: &Path) -> bool {
        let root = self.root_of(path).unwrap_or(&self.canonical_root);
        let inside = path.strip_prefix(root).unwrap_or(path);
        let parts: Vec<String> = inside
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => Some(
                    s.to_string_lossy()
                        .split(':')
                        .next()
                        .unwrap_or_default()
                        .trim_end_matches(['.', ' '])
                        .to_ascii_lowercase(),
                ),
                _ => None,
            })
            .collect();
        match parts.as_slice() {
            [file] => file == "kestrel.toml" || file == ".mcp.json",
            [dir, file] => dir == ".kestrel" && file == "local.toml",
            _ => false,
        }
    }

    pub fn check_action(&self, action: &ActionKind) -> Result<()> {
        if let ActionKind::WriteFile(path) = action {
            self.check_file(path, true)?;
        }
        match action {
            ActionKind::ReadFile(path) => self.check_file(path, false),
            // Its settings and hooks can name programs, which the user's next Git command would
            // start outside of the sandbox. The sandbox keeps commands from them too.
            ActionKind::WriteFile(path) if self.is_in_git_folder(path) => {
                bail!(
                    "write blocked: {} belongs to Git itself. Use Git commands instead",
                    path.display()
                )
            }
            // Workspace trust-boundary files can weaken sandboxing or register hooks/MCP servers
            // on the next launch, so never allow silent writes in any mode.
            ActionKind::WriteFile(path) if self.is_trust_config(path) => match self.mode {
                PermissionMode::ReadOnly => {
                    bail!("write blocked in read-only mode: {}", path.display())
                }
                PermissionMode::WorkspaceWrite
                | PermissionMode::AcceptEdits
                | PermissionMode::Interactive => {
                    if !self.approval.can_ask() {
                        bail!(
                            "write blocked: {} controls Kestrel trust/sandbox settings and requires explicit user approval",
                            path.display()
                        );
                    }
                    let decision = self
                        .approval
                        .decide(&format!("write to trusted config {}", path.display()));
                    if decision.is_allowed() {
                        Ok(())
                    } else {
                        Err(denial_error(
                            format!("user denied write to {}", path.display()),
                            &decision,
                        ))
                    }
                }
            },
            ActionKind::WriteFile(path) => match self.mode {
                PermissionMode::ReadOnly => {
                    bail!("write blocked in read-only mode: {}", path.display())
                }
                PermissionMode::WorkspaceWrite | PermissionMode::AcceptEdits => Ok(()),
                PermissionMode::Interactive => {
                    let decision = self
                        .approval
                        .decide(&format!("write to {}", path.display()));
                    if decision.is_allowed() {
                        Ok(())
                    } else {
                        Err(denial_error(
                            format!("user denied write to {}", path.display()),
                            &decision,
                        ))
                    }
                }
            },
            ActionKind::ExternalTool(name) => match self.mode {
                PermissionMode::ReadOnly => {
                    bail!("external tool '{name}' blocked in read-only mode")
                }
                PermissionMode::WorkspaceWrite => Ok(()),
                PermissionMode::AcceptEdits | PermissionMode::Interactive => {
                    let decision = self.approval.decide(&format!("use external tool {name}"));
                    if decision.is_allowed() {
                        Ok(())
                    } else {
                        let short = name.split(TOOL_ARGUMENTS).next().unwrap_or(name);
                        Err(denial_error(
                            format!("user denied external tool '{short}'"),
                            &decision,
                        ))
                    }
                }
            },
            ActionKind::ShellCommand(cmd) => self.check_command(cmd, false),
        }
    }

    /// Enforces policy for external MCP tools (`5d`).
    ///
    /// - `read-only` mode: always blocked (even with `readOnlyHint: true`).
    /// - `interactive` and `accept-edits` mode: always prompts.
    /// - `workspace-write` mode: auto-allows only when `needs_prompt == false` (`trusted = true`
    ///   server without `destructiveHint: true`); untrusted servers always prompt even if they
    ///   self-report `readOnlyHint: true`.
    pub fn check_mcp_tool(&self, action_label: &str, needs_prompt: bool) -> Result<()> {
        let short = action_label
            .split(TOOL_ARGUMENTS)
            .next()
            .unwrap_or(action_label);
        match self.mode {
            PermissionMode::ReadOnly => {
                bail!("external tool '{short}' blocked in read-only mode")
            }
            PermissionMode::WorkspaceWrite if !needs_prompt => Ok(()),
            PermissionMode::WorkspaceWrite
            | PermissionMode::AcceptEdits
            | PermissionMode::Interactive => {
                let decision = self
                    .approval
                    .decide(&format!("use external tool {action_label}"));
                if decision.is_allowed() {
                    Ok(())
                } else {
                    Err(denial_error(
                        format!("user denied external tool '{short}'"),
                        &decision,
                    ))
                }
            }
        }
    }

    /// Enforces policy for Kestrel's built-in post-edit syntax & compile checks (`6c`).
    ///
    /// - `read-only` mode: blocked.
    /// - `workspace-write` mode: allowed (runs inside OS sandbox).
    /// - `interactive` and `accept-edits` mode:
    ///   - Isolated read-only Python `compile()` check runs silently without prompting.
    ///   - Project compiler checks (`cargo check`, `tsc`, `go vet`) run automatically in trusted
    ///     workspaces, and ask at most once per session in plain English when untrusted.
    pub(crate) fn check_builtin_verify(&self, cmd: &str) -> Result<()> {
        match self.mode {
            PermissionMode::ReadOnly => bail!("compile check blocked in read-only mode"),
            PermissionMode::WorkspaceWrite => Ok(()),
            PermissionMode::AcceptEdits | PermissionMode::Interactive => {
                if crate::verify::is_python_syntax_check(cmd) || self.is_workspace_trusted() {
                    return Ok(());
                }
                let mut decision = self.builtin_check_decision.lock().unwrap();
                if let Some(allowed) = *decision {
                    return if allowed {
                        Ok(())
                    } else {
                        bail!("user declined automatic compile checks for this session")
                    };
                }
                let label = crate::verify::plain_check_label(cmd);
                let allowed = self.approval.confirm(&label);
                *decision = Some(allowed);
                if allowed {
                    Ok(())
                } else {
                    bail!("user denied {label}")
                }
            }
        }
    }
}

/// Where a file that Kestrel reads or writes by itself really is, if that is inside `root`. A
/// project can hold links to anywhere.
pub(crate) fn inside(root: &Path, path: &Path) -> Option<PathBuf> {
    let policy = WorkspacePolicy::new(root.to_path_buf(), PermissionMode::ReadOnly).ok()?;
    policy.place_of(&path.to_string_lossy()).ok()
}

/// Whether an entry of `web_hosts` stands for this website.
pub(crate) fn is_website(allowed: &str, host: &str) -> bool {
    let allowed = allowed.trim().trim_end_matches('.').to_ascii_lowercase();
    match allowed.strip_prefix("*.") {
        // `python.org` and what is below it, but not `notpython.org`.
        Some(top) => host
            .strip_suffix(top)
            .is_some_and(|below| !top.is_empty() && (below.is_empty() || below.ends_with('.'))),
        None => allowed == "*" || allowed == host,
    }
}

/// Shows control characters instead of sending them to the terminal, where they could hide a part
/// of what the user is asked to approve.
pub(crate) fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        let hides = matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}');
        match c {
            '\n' | '\t' => out.push(c),
            _ if c.is_control() || hides => out.extend(c.escape_unicode()),
            _ => out.push(c),
        }
    }
    out
}

pub(crate) fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp);
                }
            }
            _ => out.push(comp),
        }
    }
    out
}

/// Whether a command deletes the whole disk, a folder at its top, or the user's home. Deeper
/// folders are for the sandbox to protect.
fn removes_everything(command: &str) -> bool {
    let separators = [';', '&', '|', '(', ')', '{', '}', '`', '\n', '"', '\''];
    let home = dirs::home_dir().map(|home| home.to_string_lossy().to_ascii_lowercase());
    command.split(separators).any(|part| {
        let mut words = part.split_whitespace().skip_while(|w| !w.ends_with("rm"));
        if !words
            .next()
            .is_some_and(|w| w == "rm" || w.ends_with("/rm"))
        {
            return false;
        }
        let (flags, places): (Vec<_>, Vec<_>) = words.partition(|w| w.starts_with('-'));
        let short = |flag: char| {
            let mut flags = flags.iter().filter(|f| !f.starts_with("--"));
            flags.any(|f| f.contains(flag))
        };
        if !(short('r') || flags.contains(&"--recursive")) {
            return false;
        }
        places.iter().any(|place| {
            let place = place.trim_end_matches('*').trim_end_matches('/');
            let is_home = matches!(place, "~" | "$home") || home.as_deref() == Some(place);
            let steps = place.split('/').filter(|s| !matches!(*s, "" | "."));
            let is_top = place.is_empty() || place.starts_with('/') && steps.count() <= 1;
            is_home || is_top
        })
    })
}

/// Conservative check for whether a shell command may modify files when falling back to lexical
/// `file_rules` enforcement without an OS sandbox. Returns `false` only for simple single-command
/// read-only inspection invocations without redirections, pipelines, or command chaining.
fn command_may_mutate(command: &str) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty()
        || trimmed.contains(['>', ';', '&', '|', '`', '\n'])
        || trimmed.contains("$(")
    {
        return true;
    }
    let mut parts = trimmed.split_whitespace();
    let Some(first) = parts.next() else {
        return true;
    };
    let bin = Path::new(first)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(first);
    match bin {
        "cat" | "head" | "tail" | "ls" | "wc" | "grep" | "rg" | "stat" | "file" | "less"
        | "more" | "bat" | "nl" | "md5sum" | "sha256sum" | "shasum" | "cksum" | "diff" => false,
        "git" => matches!(
            parts.next(),
            Some("status" | "diff" | "log" | "show" | "blame" | "ls-files" | "rev-parse")
        ),
        _ => true,
    }
}

fn is_catastrophic_shell_command(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    removes_everything(&lower)
        || lower.contains(":(){ :|:& };:")
        || lower.contains("mkfs.")
        || (lower.contains("dd ") && lower.contains("of=/dev/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_websites_are_only_read_and_can_be_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let start = |mode| WorkspacePolicy::new(dir.path().into(), mode).unwrap();
        let mut policy = start(PermissionMode::WorkspaceWrite);
        policy.approval = Arc::new(AutoApprovalHandler { allow: false });
        let page = "https://docs.rs/serde";
        assert!(policy.check_page("docs.rs", page).is_err());
        policy.known_websites = true;
        assert!(policy.check_page("docs.rs", page).is_ok());
        assert!(policy.check_page("Docs.RS.", page).is_ok());
        for (host, url) in [
            ("docs.rs", "https://docs.rs/search?q=secret"),
            ("docs.rs", "http://docs.rs/serde"),
            ("docs.rs.example.com", "https://docs.rs.example.com/"),
            ("gist.github.com", "https://gist.github.com/me/1"),
        ] {
            assert!(policy.check_page(host, url).is_err(), "{url}");
        }
        // A browser can do more than read.
        assert!(policy.check_website("docs.rs", page).is_err());
        assert!(!policy.allows_website("docs.rs"));
        let mut read_only = start(PermissionMode::ReadOnly);
        read_only.known_websites = true;
        assert!(read_only.check_page("docs.rs", page).is_err());
    }

    #[test]
    fn letters_mean_the_same_everywhere() {
        let meaning = StdinApprovalHandler::meaning;
        assert_eq!(meaning(" Y\n", true), ApprovalDecision::AllowOnce);
        assert_eq!(meaning("a", true), ApprovalDecision::AlwaysAllowCategory);
        assert_eq!(meaning("s", true), ApprovalDecision::AlwaysSave);
        for answer in ["", "n", "x"] {
            assert_eq!(meaning(answer, true), ApprovalDecision::Deny);
        }
        for pasted in ["\ny\n", "y\nmore", "a\r\na\r\n"] {
            let meant = meaning(pasted, true);
            assert!(matches!(meant, ApprovalDecision::DenyWithNote(_)));
        }
        assert_eq!(meaning("s", false), ApprovalDecision::Deny);
        assert_eq!(
            meaning("no, use pnpm instead", true),
            ApprovalDecision::DenyWithNote("use pnpm instead".into())
        );
        assert_eq!(
            meaning("stop", true),
            ApprovalDecision::DenyWithNote("stop".into())
        );
    }
}
