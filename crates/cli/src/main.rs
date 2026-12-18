//! `ferret`: runs FetchFerret collections and requests without the app, for CI and scripts.
//!
//! Exit codes: 0 when everything passed, 1 when a request failed or errored, 2 when it
//! couldn't start (no project, no such collection, bad options) and 130 when interrupted.

use std::{
    io::Write,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex},
};

use clap::{Args, Parser, Subcommand};
use fetchferret_core::{
    collection::{self, Collection, Progress, RunOutcome, Stage, StageResult, StageStatus, report},
    cookies::CookieJar,
    history::History,
    network::Network,
    project,
    runner::Setup,
    script::Cancel,
    vars::{Values, valid_environment_name},
};

const PASSED: u8 = 0;
const FAILED: u8 = 1;
const COULDNT_RUN: u8 = 2;
const INTERRUPTED: u8 = 130;

#[derive(Parser)]
#[command(
    name = "ferret",
    version,
    about = "Runs FetchFerret collections and requests from the command line",
    after_help = "Secrets are never taken from the command line or saved: put them in environment \
variables or a .env file, as the project's variables declare."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run a collection, request by request
    Run {
        /// The collection's name, such as "Checkout flow"
        collection: String,
        /// Stop at the first failure, or not, whatever the collection says
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        stop_on_failure: Option<bool>,
        #[command(flatten)]
        common: Common,
    },
    /// Send one or more requests, and print the response body
    Send {
        /// Requests by path inside requests/, such as orders/get-order
        #[arg(required = true)]
        requests: Vec<String>,
        /// Print the status line and headers before the body
        #[arg(short, long)]
        include: bool,
        #[command(flatten)]
        common: Common,
    },
}

#[derive(Args)]
struct Common {
    /// The project folder. Defaults to the closest folder from here up with a project.yaml
    #[arg(short, long, env = "FETCHFERRET_PROJECT", value_name = "DIR")]
    project: Option<PathBuf>,
    /// The environment to use. Defaults to the project's Default environment
    #[arg(short, long, env = "FETCHFERRET_ENV", value_name = "NAME")]
    env: Option<String>,
    /// Set a variable for this run. For secrets use environment variables instead, as the
    /// command line is visible to other programs
    #[arg(long = "var", value_name = "NAME=VALUE")]
    vars: Vec<String>,
    /// Fail a request with no tests of its own if the response is 4xx or 5xx
    #[arg(long)]
    fail_on_http_error: bool,
    /// How long to wait between requests, such as 250ms
    #[arg(long, value_name = "TIME")]
    delay: Option<String>,
    /// Write a JUnit XML report to this file
    #[arg(long, value_name = "FILE")]
    junit: Option<PathBuf>,
    /// Write a JSON report to this file
    #[arg(long, value_name = "FILE")]
    json: Option<PathBuf>,
    /// Put each response's headers and body in the JSON report. They can hold secrets
    #[arg(long)]
    include_responses: bool,
    /// Show passing tests and what scripts logged
    #[arg(short, long)]
    verbose: bool,
}

/// Why it couldn't start, which isn't the same as a request failing.
struct Usage(String);

impl<T: ToString> From<T> for Usage {
    fn from(e: T) -> Self {
        Usage(e.to_string())
    }
}

/// The closest folder from `from` up that holds a project.yaml.
fn find_project(from: &Path) -> Option<PathBuf> {
    from.ancestors()
        .find(|dir| dir.join("project.yaml").is_file())
        .map(Path::to_path_buf)
}

/// `collections/Checkout flow.yaml` and `Checkout flow` are the same collection.
fn collection_name(arg: &str) -> &str {
    let arg = arg.strip_prefix("collections/").unwrap_or(arg);
    arg.strip_suffix(".yaml").unwrap_or(arg)
}

/// `requests/orders/get.http.yaml` and `orders/get` are the same request.
fn request_path(arg: &str) -> &str {
    arg.strip_prefix("requests/").unwrap_or(arg)
}

fn parse_vars(vars: &[String]) -> Result<Vec<(String, String)>, Usage> {
    vars.iter()
        .map(|v| match v.split_once('=') {
            Some((name, value)) if !name.trim().is_empty() => {
                Ok((name.trim().to_string(), value.to_string()))
            }
            _ => Err(Usage(format!("`--var {v}` should be NAME=VALUE"))),
        })
        .collect()
}

fn pick_environment(root: &Path, name: Option<&str>) -> Result<Option<String>, Usage> {
    let Some(name) = name.filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    if valid_environment_name(name)
        && root
            .join("environments")
            .join(format!("{name}.yaml"))
            .is_file()
    {
        return Ok(Some(name.to_string()));
    }
    let known = project::open(root)?.environments;
    Err(Usage(if known.is_empty() {
        format!("there's no environment called {name}, and this project has none")
    } else {
        format!(
            "there's no environment called {name}. This project has: {}",
            known.join(", ")
        )
    }))
}

/// Where the run's own output goes. A request's response is what `send` prints on stdout, so
/// its progress goes to stderr and a pipe gets only the response.
#[derive(Clone, Copy)]
struct Out {
    to_stderr: bool,
}

impl Out {
    fn line(self, text: &str) {
        if self.to_stderr {
            let _ = writeln!(std::io::stderr(), "{text}");
        } else {
            let _ = writeln!(std::io::stdout(), "{text}");
        }
    }
}

fn took(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}

fn label(status: StageStatus) -> &'static str {
    match status {
        StageStatus::Passed => "PASS ",
        StageStatus::Failed => "FAIL ",
        StageStatus::Error => "ERROR",
        StageStatus::Skipped => "SKIP ",
        StageStatus::NotRun => "---- ",
    }
}

fn show_stage(out: Out, r: &StageResult, verbose: bool) {
    let code = r
        .response
        .as_ref()
        .map_or(String::new(), |response| format!("  {}", response.status));
    let time = if r.duration_ms > 0 {
        format!("  {}", took(r.duration_ms))
    } else {
        String::new()
    };
    out.line(&format!(
        "  {} {}. {}{code}{time}",
        label(r.status),
        r.index + 1,
        collection::display_path(&r.path)
    ));
    let detail = match (&r.message, r.status) {
        (_, StageStatus::NotRun) => Some("not run".to_string()),
        (Some(m), StageStatus::Failed | StageStatus::Error | StageStatus::Skipped) => {
            Some(m.clone())
        }
        _ => None,
    };
    if let Some(detail) = detail {
        out.line(&format!("         {detail}"));
    }
    for test in &r.tests {
        if !test.passed {
            out.line(&format!("         x {}: {}", test.name, test.message));
        } else if verbose {
            out.line(&format!("         ok {}", test.name));
        }
    }
    if verbose {
        for line in &r.console {
            out.line(&format!("         > [{}] {}", line.level, line.text));
        }
    }
}

fn show_summary(out: Out, outcome: &RunOutcome) {
    let s = &outcome.summary;
    let mut parts = vec![format!("{} passed", s.passed)];
    for (n, what) in [
        (s.failed, "failed"),
        (s.errors, "with errors"),
        (s.skipped, "skipped"),
        (s.not_run, "not run"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {what}"));
        }
    }
    let verdict = if s.cancelled {
        "Interrupted"
    } else if s.ok() {
        "Passed"
    } else {
        "Failed"
    };
    let tests = if s.tests_failed > 0 {
        format!("{} tests passed, {} failed", s.tests_passed, s.tests_failed)
    } else {
        format!("{} tests passed", s.tests_passed)
    };
    out.line(&format!(
        "\n{verdict}: {}. {tests}. {}",
        parts.join(", "),
        took(s.duration_ms)
    ));
}

fn write_report(path: &Path, text: &str) -> Result<(), Usage> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| Usage(format!("couldn't write {}: {e}", path.display())))?;
    }
    std::fs::write(path, text).map_err(|e| Usage(format!("couldn't write {}: {e}", path.display())))
}

struct Job {
    /// What the reports call it.
    name: String,
    collection: Collection,
    /// `send` prints the responses themselves.
    responses: Option<bool>,
}

async fn go(
    job: Job,
    root: PathBuf,
    common: Common,
    stop_on_failure: Option<bool>,
) -> Result<u8, Usage> {
    let out = Out {
        to_stderr: job.responses.is_some(),
    };
    let environment = pick_environment(&root, common.env.as_deref())?;
    let mut collection = job.collection;
    if let Some(stop) = stop_on_failure {
        collection.stop_on_failure = stop;
    }
    collection.fail_on_http_error |= common.fail_on_http_error;
    if common.delay.is_some() {
        collection.delay = common.delay.clone();
    }

    // What `--var` sets wins over every other source, as what a script sets does.
    let mut values = Values::default();
    for (name, value) in parse_vars(&common.vars)? {
        values.script.insert(name, value);
    }
    let cancel = Arc::new(Cancel::default());
    let setup = Setup::new(
        root,
        environment.clone(),
        Arc::new(|name| std::env::var(name).ok()),
        Arc::new(Mutex::new(values)),
        cancel.clone(),
        Arc::new(Network {
            jar: Some(Arc::new(CookieJar::new())),
            ..Network::default()
        }),
        Arc::new(History::new()),
    );
    {
        let cancel = cancel.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                cancel.cancel();
            }
        });
    }

    out.line(&match &environment {
        Some(env) => format!("{} ({env})", job.name),
        None => job.name.clone(),
    });
    let verbose = common.verbose;
    let outcome = collection::run(setup, &collection, move |progress| {
        if let Progress::Finished { result } = progress {
            show_stage(out, &result, verbose);
        }
    })
    .await
    .map_err(Usage)?;
    show_summary(out, &outcome);

    if let Some(responses) = job.responses {
        print_responses(&outcome, responses);
    }
    if let Some(path) = &common.junit {
        write_report(path, &report::junit(&job.name, &outcome))?;
    }
    if let Some(path) = &common.json {
        let json = report::json(
            &job.name,
            environment.as_deref(),
            &outcome,
            common.include_responses,
        );
        write_report(path, &(serde_json::to_string_pretty(&json)? + "\n"))?;
    }
    Ok(if outcome.summary.cancelled {
        INTERRUPTED
    } else if outcome.summary.ok() {
        PASSED
    } else {
        FAILED
    })
}

/// What `send` is for: the responses, on stdout.
fn print_responses(outcome: &RunOutcome, include: bool) {
    let mut stdout = std::io::stdout().lock();
    for result in &outcome.results {
        let Some(r) = &result.response else { continue };
        if include {
            let _ = writeln!(stdout, "{} {}", r.status, r.status_text);
            for (name, value) in &r.headers {
                let _ = writeln!(stdout, "{name}: {value}");
            }
            let _ = writeln!(stdout);
        }
        if r.binary {
            let _ = writeln!(
                std::io::stderr(),
                "ferret: {} is binary ({} bytes), so it isn't printed",
                collection::display_path(&result.path),
                r.size
            );
        } else {
            let _ = stdout.write_all(r.body.as_bytes());
            if !r.body.ends_with('\n') {
                let _ = writeln!(stdout);
            }
        }
    }
}

async fn start(cli: Cli) -> Result<u8, Usage> {
    match cli.command {
        Command::Run {
            collection,
            stop_on_failure,
            common,
        } => {
            let root = root_of(&common)?;
            let name = collection_name(&collection).to_string();
            let loaded = project::load_collection(&root, &name)?;
            let job = Job {
                name,
                collection: loaded.collection,
                responses: None,
            };
            go(job, root, common, stop_on_failure).await
        }
        Command::Send {
            requests,
            include,
            common,
        } => {
            let root = root_of(&common)?;
            let paths: Vec<_> = requests.iter().map(|r| request_path(r)).collect();
            let job = Job {
                name: paths.join(", "),
                collection: Collection {
                    stages: paths.iter().map(|p| Stage::for_path(p)).collect(),
                    ..Collection::default()
                },
                responses: Some(include),
            };
            go(job, root, common, None).await
        }
    }
}

fn root_of(common: &Common) -> Result<PathBuf, Usage> {
    let root = match &common.project {
        Some(dir) => dir.clone(),
        None => find_project(&std::env::current_dir()?).ok_or_else(|| {
            Usage("no project.yaml here or in any folder above. Use --project to say where".into())
        })?,
    };
    project::open(&root)?;
    Ok(root)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match start(cli).await {
        Ok(code) => ExitCode::from(code),
        Err(Usage(message)) => {
            eprintln!("ferret: {message}");
            ExitCode::from(COULDNT_RUN)
        }
    }
}
