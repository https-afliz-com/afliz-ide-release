//! Gateway configuration: environment (development · sandbox · production), where data lives, the bearer token, and
//! the endpoints tests may point at fakes (outside production builds only).

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KoyEnv {
    /// `npm run dev`: your own data in ~/.koy, real providers.
    Development,
    /// Isolated stub data (.sandbox/), the deterministic stub model; for demos and e2e tests.
    Sandbox,
    /// Packaged release builds only; stubs can never be switched on.
    Production,
}
impl KoyEnv {
    pub fn as_str(&self) -> &'static str {
        match self {
            KoyEnv::Development => "development",
            KoyEnv::Sandbox => "sandbox",
            KoyEnv::Production => "production",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "development" => Some(Self::Development),
            "sandbox" => Some(Self::Sandbox),
            "production" => Some(Self::Production),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailDriverKind {
    Os,
    File,
}

#[derive(Debug, Clone)]
pub struct Endpoints {
    pub web: String,
    pub api: String,
}
#[derive(Debug, Clone)]
pub struct JiraEndpoints {
    pub auth: String,
    pub api: String,
}

/// Is the stub model / demo data compiled in? Release builds are built without the `sandbox` feature.
pub const SANDBOX_AVAILABLE: bool = cfg!(feature = "sandbox");

#[derive(Debug, Clone)]
pub struct Config {
    /// Where global state (providers, models, settings, recent projects) lives.
    pub data_dir: PathBuf,
    pub host: String,
    pub port: u16,
    /// Bearer token required on every API call (authenticated local IPC, PRD §5).
    pub token: String,
    pub env: KoyEnv,
    /// Run the agent loop for started tasks (off only in tests that need tasks to stay `running`).
    pub run_agents: bool,
    /// Use the deterministic stub model instead of calling providers (sandbox and tests only).
    pub stub_llm: bool,
    /// Mail goes through the OS mail app or, in the sandbox and tests, a mailbox file.
    pub mail_driver: MailDriverKind,
    /// This machine's RAM — local models that won't fit are never routed to.
    pub memory_bytes: u64,
    /// Where Ollama keeps pulled models (OLLAMA_MODELS or ~/.ollama/models).
    pub ollama_models_dir: PathBuf,
    /// Ollama binary KOY may start when no Ollama server is running (the light runner in ~/.koy/runtime).
    pub ollama_bin: Option<PathBuf>,
    /// GitHub OAuth App client ID for device-flow sign-in (KOY_GITHUB_CLIENT_ID); Settings can also provide one.
    pub github_client_id: Option<String>,
    pub github_endpoints: Endpoints,
    pub jira_endpoints: JiraEndpoints,
    pub jira_callback_port: u16,
    /// Product version reported with feedback and on /health.
    pub version: String,
    pub platform: &'static str,
    pub cors_origins: Vec<String>,
}

/// Values a caller sets explicitly (the desktop shell, the CLI, tests); anything left `None` comes from the environment.
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    pub data_dir: Option<PathBuf>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub token: Option<String>,
    pub env: Option<KoyEnv>,
    pub run_agents: Option<bool>,
    pub stub_llm: Option<bool>,
    pub mail_driver: Option<MailDriverKind>,
    pub memory_bytes: Option<u64>,
    pub ollama_models_dir: Option<PathBuf>,
    pub version: Option<String>,
    pub cors_origins: Option<Vec<String>>,
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok()
}
fn env_nonempty(k: &str) -> Option<String> {
    env(k).filter(|v| !v.is_empty())
}

/// The OS name as Node reports it (`process.platform`).
pub fn platform() -> &'static str {
    if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(windows) {
        "win32"
    } else {
        "linux"
    }
}

pub fn load(o: Overrides) -> anyhow::Result<Config> {
    let env_kind = o.env.unwrap_or_else(|| {
        env("KOY_ENV").and_then(|v| KoyEnv::parse(&v)).unwrap_or(if env("NODE_ENV").as_deref() == Some("production") {
            KoyEnv::Production
        } else {
            KoyEnv::Development
        })
    });
    let home = crate::util::home_dir();
    let managed_ollama = home.join(".koy").join("runtime").join("ollama").join(if cfg!(windows) { "ollama.exe" } else { "ollama" });
    let not_prod = env_kind != KoyEnv::Production;
    let mut cfg = Config {
        env: env_kind,
        data_dir: o.data_dir.unwrap_or_else(|| {
            env("KOY_DATA_DIR").map(PathBuf::from).unwrap_or_else(|| {
                if env_kind == KoyEnv::Sandbox {
                    std::env::current_dir().unwrap_or_default().join(".sandbox").join("data")
                } else {
                    home.join(".koy")
                }
            })
        }),
        host: o.host.or_else(|| env_nonempty("KOY_HOST")).unwrap_or_else(|| "127.0.0.1".into()),
        port: o.port.unwrap_or_else(|| env("KOY_PORT").and_then(|p| p.parse().ok()).unwrap_or(4317)),
        token: o.token.unwrap_or_else(|| {
            env("KOY_TOKEN").unwrap_or_else(|| if env_kind == KoyEnv::Production { crate::util::rand_hex(24) } else { "dev-token".into() })
        }),
        run_agents: o.run_agents.unwrap_or_else(|| env("KOY_RUN_AGENTS").as_deref() != Some("0")),
        stub_llm: o.stub_llm.unwrap_or_else(|| match env("KOY_STUB_LLM").as_deref() {
            Some("1") => true,
            Some("0") => false,
            _ => env_kind == KoyEnv::Sandbox,
        }),
        mail_driver: o.mail_driver.unwrap_or_else(|| match env("KOY_MAIL_DRIVER").as_deref() {
            Some("file") => MailDriverKind::File,
            Some("os") => MailDriverKind::Os,
            _ if env_kind == KoyEnv::Sandbox => MailDriverKind::File,
            _ => MailDriverKind::Os,
        }),
        memory_bytes: o.memory_bytes.or_else(|| env("KOY_MEMORY_BYTES").and_then(|v| v.parse().ok())).unwrap_or_else(|| {
            let mut s = sysinfo::System::new();
            s.refresh_memory();
            s.total_memory()
        }),
        ollama_models_dir: o.ollama_models_dir.unwrap_or_else(|| {
            env("OLLAMA_MODELS").map(PathBuf::from).unwrap_or_else(|| home.join(".ollama").join("models"))
        }),
        // KOY_OLLAMA_BIN="" means: never start one.
        ollama_bin: match env("KOY_OLLAMA_BIN") {
            Some(v) if v.is_empty() => None,
            Some(v) => Some(PathBuf::from(v)),
            None => managed_ollama.exists().then_some(managed_ollama),
        },
        github_client_id: env_nonempty("KOY_GITHUB_CLIENT_ID"),
        version: o.version.unwrap_or_else(|| env_nonempty("KOY_VERSION").unwrap_or_else(|| "0.0.0".into())),
        jira_endpoints: JiraEndpoints {
            auth: env_nonempty("KOY_JIRA_AUTH").filter(|_| not_prod).unwrap_or_else(|| "https://auth.atlassian.com".into()),
            api: env_nonempty("KOY_JIRA_API").filter(|_| not_prod).unwrap_or_else(|| "https://api.atlassian.com".into()),
        },
        jira_callback_port: env("KOY_JIRA_CALLBACK_PORT").and_then(|p| p.parse().ok()).filter(|p| *p > 0).unwrap_or(47517),
        github_endpoints: Endpoints {
            web: env_nonempty("KOY_GITHUB_WEB").filter(|_| not_prod).unwrap_or_else(|| "https://github.com".into()),
            api: env_nonempty("KOY_GITHUB_API").filter(|_| not_prod).unwrap_or_else(|| "https://api.github.com".into()),
        },
        platform: platform(),
        cors_origins: o.cors_origins.or_else(|| env_nonempty("KOY_CORS_ORIGINS").map(|v| v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())).unwrap_or_else(|| vec!["http://localhost:5173".into(), "http://127.0.0.1:5173".into()]),
    };
    // Release builds never run on stub data, whatever the environment or caller says.
    if cfg.env == KoyEnv::Production {
        cfg.stub_llm = false;
        cfg.mail_driver = MailDriverKind::Os;
        cfg.github_endpoints = Endpoints { web: "https://github.com".into(), api: "https://api.github.com".into() };
        cfg.jira_endpoints = JiraEndpoints { auth: "https://auth.atlassian.com".into(), api: "https://api.atlassian.com".into() };
    }
    // Production builds contain no stub model or demo data: refuse to start in a mode that would need them.
    if !SANDBOX_AVAILABLE && (cfg.env == KoyEnv::Sandbox || cfg.stub_llm || cfg.mail_driver == MailDriverKind::File) {
        anyhow::bail!("Sandbox mode, the stub model and demo data are not part of production builds — use a development build for them");
    }
    Ok(cfg)
}
