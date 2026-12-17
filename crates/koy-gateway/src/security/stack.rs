//! Which attack-class guidance fits a project, from cheap file checks: the dependencies its manifests name (package.json,
//! Cargo.toml, pyproject.toml / requirements.txt, go.mod, Gemfile, composer.json, pom.xml, build.gradle) and the files
//! that mark a stack (tauri.conf.json, Dockerfile, .github/workflows, *.tf, …). The project root, its folders one level
//! down, and the folders inside apps/, packages/, crates/, services/ and libs/ — nothing deeper, and no file is executed.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Folders never looked into.
const SKIP: &[&str] = &[".git", "node_modules", ".koy", "dist", "build", "out", "release", "target", "vendor", ".venv", "venv", "coverage", ".next", ".sandbox"];
const NESTED: &[&str] = &["apps", "packages", "crates", "services", "libs"];

/// One selected companion and why ("package.json: openai, @modelcontextprotocol/sdk").
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub key: &'static str,
    pub why: String,
}

#[derive(Default)]
struct Facts {
    /// Dependency names, lower-cased, with where they were declared.
    deps: Vec<(String, String)>,
    /// Marker files, relative to the project root.
    files: BTreeSet<String>,
}

fn dirs(root: &Path) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    let sub = |d: &Path| -> Vec<PathBuf> {
        let Ok(rd) = std::fs::read_dir(d) else { return vec![] };
        let mut v: Vec<PathBuf> = rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).filter(|e| !SKIP.contains(&e.file_name().to_string_lossy().as_ref())).map(|e| e.path()).collect();
        v.sort();
        v.truncate(60);
        v
    };
    for d in sub(root) {
        let nested = d.file_name().is_some_and(|n| NESTED.contains(&n.to_string_lossy().as_ref()));
        out.push(d.clone());
        if nested {
            out.extend(sub(&d));
        }
    }
    out
}

fn read(p: &Path) -> Option<String> {
    // Manifests are small; a huge file is not one.
    std::fs::metadata(p).ok().filter(|m| m.is_file() && m.len() < 2_000_000)?;
    std::fs::read_to_string(p).ok()
}

fn package_json_deps(text: &str) -> Vec<String> {
    let Ok(j) = serde_json::from_str::<serde_json::Value>(text) else { return vec![] };
    ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"].iter().filter_map(|k| j[*k].as_object()).flat_map(|o| o.keys().map(|k| k.to_lowercase())).collect()
}
/// The keys of every `[…dependencies…]` table (and `[dependencies.name]` headers). Not a TOML parser: enough for names.
fn cargo_deps(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut in_deps = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            let h = line.trim_matches(|c| c == '[' || c == ']');
            in_deps = h.ends_with("dependencies");
            if let Some((t, name)) = h.rsplit_once('.') {
                if t.ends_with("dependencies") {
                    out.push(name.trim_matches('"').to_lowercase());
                }
            }
            continue;
        }
        if in_deps {
            if let Some(c) = crate::re!(r#"^"?([A-Za-z0-9_-]+)"?(?:\.workspace)?\s*="#).captures(line) {
                out.push(c[1].to_lowercase());
            }
        }
    }
    out
}
/// Words of a requirements-style file: package names and module paths.
fn words(text: &str) -> Vec<String> {
    let mut out = vec![];
    for w in crate::re!(r"[A-Za-z0-9_.@/-]+").find_iter(text) {
        let w = w.as_str().to_lowercase();
        if let Some(last) = w.rsplit('/').next().filter(|l| *l != w) {
            out.push(last.to_string());
        }
        out.push(w);
    }
    out
}

fn facts(root: &Path) -> Facts {
    let mut f = Facts::default();
    let rel = |p: &Path| p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/");
    for d in dirs(root) {
        let mark = |f: &mut Facts, name: &str| {
            if d.join(name).exists() {
                let r = rel(&d.join(name));
                f.files.insert(r);
            }
        };
        let add = |f: &mut Facts, file: &str, names: Vec<String>| {
            let at = rel(&d.join(file));
            f.deps.extend(names.into_iter().map(|n| (n, at.clone())));
        };
        if let Some(t) = read(&d.join("package.json")) {
            add(&mut f, "package.json", package_json_deps(&t));
            mark(&mut f, "package.json");
        }
        for (file, cargo) in [("Cargo.toml", true), ("src-tauri/Cargo.toml", true), ("pyproject.toml", false), ("requirements.txt", false), ("go.mod", false), ("Gemfile", false), ("composer.json", false), ("pom.xml", false), ("build.gradle", false), ("build.gradle.kts", false), ("pubspec.yaml", false)] {
            if let Some(t) = read(&d.join(file)) {
                add(&mut f, file, if cargo { cargo_deps(&t) } else { words(&t) });
                mark(&mut f, file);
            }
        }
        for m in [
            "tauri.conf.json", "src-tauri/tauri.conf.json", "electron-builder.yml", "electron-builder.json", "capacitor.config.json", "capacitor.config.ts", "AndroidManifest.xml", "app/src/main/AndroidManifest.xml", "Info.plist",
            "Dockerfile", "docker-compose.yml", "docker-compose.yaml", "compose.yml", "compose.yaml", "Chart.yaml", "kustomization.yaml", "serverless.yml", "wrangler.toml", "fly.toml", "vercel.json", "netlify.toml", "cdk.json", "Pulumi.yaml", "app.yaml",
            "k8s", "kubernetes", "helm", "charts", "terraform", "infra",
            ".github/workflows", ".gitlab-ci.yml", ".circleci", "Jenkinsfile", "azure-pipelines.yml", "bitbucket-pipelines.yml",
            "CMakeLists.txt", "meson.build", "binding.gyp", "configure.ac", "build.zig",
            "prisma/schema.prisma", "migrations", "db/migrate", "schema.sql",
            "proto", "manifest.json",
            "package-lock.json", "pnpm-lock.yaml", "yarn.lock", "Cargo.lock", "poetry.lock", "go.sum",
        ] {
            mark(&mut f, m);
        }
        // Infrastructure as code and native sources, by extension, in this folder only — and model code by its name
        // (a project that calls model APIs over plain HTTP has no SDK in its manifest: llm.rs, mcp.ts, prompts/).
        let model_code = |n: &str| crate::re!(r"(?i)^(llm|mcp|prompts?|ollama|embeddings?)(\.[a-z]+)?$").is_match(n);
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten().take(400) {
                let n = e.file_name().to_string_lossy().into_owned();
                if crate::re!(r"(?i)\.(tf|c|cc|cpp|cxx|h|hpp|m|mm|proto)$").is_match(&n) || n.starts_with("Dockerfile") || model_code(&n) {
                    f.files.insert(rel(&e.path()));
                }
            }
        }
        if let Ok(rd) = std::fs::read_dir(d.join("src")) {
            for e in rd.flatten().take(400) {
                let n = e.file_name().to_string_lossy().into_owned();
                if crate::re!(r"(?i)\.(c|cc|cpp|cxx|h|hpp|m|mm|proto)$").is_match(&n) || model_code(&n) {
                    f.files.insert(rel(&e.path()));
                }
            }
        }
    }
    // A browser extension declares its manifest version.
    if let Some(m) = f.files.iter().find(|p| p.ends_with("manifest.json")).cloned() {
        if !read(&root.join(&m)).is_some_and(|t| t.contains("\"manifest_version\"")) {
            f.files.remove(&m);
        }
    }
    f
}

/// A dependency rule: exact names, or prefixes ending in `/` or `-`.
fn matches(dep: &str, rule: &str) -> bool {
    if rule.ends_with('/') || rule.ends_with('-') { dep.starts_with(rule) } else { dep == rule }
}

struct Rule {
    key: &'static str,
    deps: &'static [&'static str],
    /// Marker files: an exact relative path, or `*.ext` / `name*` for a basename.
    files: &'static [&'static str],
}
/// In priority order: when the context budget can't take every companion, the first ones are loaded.
const RULES: &[Rule] = &[
    Rule {
        key: "AI-AND-LLM",
        files: &["llm*", "mcp*", "prompt*", "ollama*", "embedding*"],
        deps: &["openai", "@anthropic-ai/", "anthropic", "langchain", "@langchain/", "langchain-", "llamaindex", "llama-index", "llama_index", "ai", "@ai-sdk/", "@modelcontextprotocol/", "mcp", "fastmcp", "rmcp", "ollama", "async-openai", "@google/genai", "@google/generative-ai", "google-generativeai", "google-genai", "cohere", "cohere-ai", "mistralai", "@mistralai/", "groq-sdk", "groq", "transformers", "@huggingface/", "huggingface-hub", "litellm", "instructor", "dspy", "semantic-kernel", "autogen", "crewai", "openai-agents", "chromadb", "pinecone", "@pinecone-database/", "weaviate-client", "qdrant-client", "@qdrant/", "llm"],
    },
    Rule {
        key: "DESKTOP-MOBILE-AND-LOCAL-IPC",
        deps: &["electron", "@tauri-apps/", "tauri", "tauri-", "react-native", "expo", "@capacitor/", "@ionic/", "cordova", "flutter", "wails", "neutralino"],
        files: &["tauri.conf.json", "src-tauri/tauri.conf.json", "electron-builder.yml", "electron-builder.json", "capacitor.config.json", "capacitor.config.ts", "AndroidManifest.xml", "app/src/main/AndroidManifest.xml", "Info.plist", "pubspec.yaml"],
    },
    Rule {
        key: "WEB-PROTOCOL-AND-AUTH",
        deps: &["express", "fastify", "koa", "@hapi/", "hapi", "@nestjs/", "next", "nuxt", "hono", "@remix-run/", "@sveltejs/kit", "astro", "axum", "actix-web", "rocket", "warp", "hyper", "poem", "tower-http", "salvo", "django", "flask", "fastapi", "starlette", "rails", "sinatra", "laravel/framework", "symfony", "spring-boot-starter-web", "gin", "echo", "fiber", "chi", "passport", "passport-", "next-auth", "@auth/", "jsonwebtoken", "jose", "jwt", "jsonwebtoken-", "oauth", "oauth2", "openid-client", "oidc", "express-session", "cookie-parser", "keycloak-js", "@okta/", "@clerk/", "lucia", "better-auth", "authlib", "pyjwt", "devise"],
        files: &[],
    },
    Rule {
        key: "CLIENT-SIDE",
        deps: &["react", "react-dom", "vue", "svelte", "@angular/core", "solid-js", "preact", "lit", "next", "nuxt", "@sveltejs/kit", "astro", "jquery", "alpinejs", "htmx.org", "dompurify", "marked", "monaco-editor", "@monaco-editor/", "leptos", "yew", "dioxus"],
        files: &["manifest.json"],
    },
    Rule {
        key: "DATA-ISOLATION-AND-LIFECYCLE",
        deps: &["pg", "postgres", "mysql", "mysql2", "mongodb", "mongoose", "@prisma/client", "prisma", "sequelize", "typeorm", "knex", "drizzle-orm", "kysely", "better-sqlite3", "sqlite3", "redis", "ioredis", "@supabase/", "firebase", "firebase-admin", "@elastic/", "elasticsearch", "sqlx", "diesel", "sea-orm", "rusqlite", "tokio-postgres", "deadpool-postgres", "mongodb-", "sqlalchemy", "psycopg2", "psycopg", "asyncpg", "pymongo", "django", "activerecord", "gorm", "pgx"],
        files: &["prisma/schema.prisma", "migrations", "db/migrate", "schema.sql"],
    },
    Rule {
        key: "PROTOCOLS-RPC-AND-MESSAGING",
        deps: &["@grpc/", "grpc", "grpcio", "tonic", "prost", "protobufjs", "google-protobuf", "graphql", "@apollo/", "apollo-server", "graphql-yoga", "async-graphql", "juniper", "kafkajs", "rdkafka", "confluent-kafka", "amqplib", "lapin", "pika", "bullmq", "bull", "nats", "async-nats", "zeromq", "zmq", "nats.go", "mqtt", "rumqttc", "ws", "socket.io", "tokio-tungstenite", "tungstenite", "@trpc/", "capnp", "thrift", "@aws-sdk/client-sqs", "@google-cloud/pubsub", "celery", "rq", "sidekiq"],
        files: &["*.proto", "proto"],
    },
    Rule {
        key: "CLOUD-AND-DEPLOYMENT",
        deps: &["@aws-sdk/", "aws-sdk", "aws-cdk-lib", "boto3", "@google-cloud/", "@azure/", "@pulumi/", "pulumi", "@cloudflare/workers-types", "wrangler", "serverless", "kubernetes", "@kubernetes/client-node", "kube"],
        files: &["Dockerfile*", "docker-compose.yml", "docker-compose.yaml", "compose.yml", "compose.yaml", "*.tf", "Chart.yaml", "kustomization.yaml", "serverless.yml", "wrangler.toml", "fly.toml", "vercel.json", "netlify.toml", "cdk.json", "Pulumi.yaml", "app.yaml", "k8s", "kubernetes", "helm", "charts", "terraform"],
    },
    Rule {
        key: "MEMORY-SAFETY-AND-BINARY",
        deps: &["libc", "bindgen", "cc", "cxx", "cmake", "windows-sys", "winapi", "nix", "libloading", "napi", "neon", "node-gyp", "node-addon-api", "cffi", "cython", "pybind11"],
        files: &["CMakeLists.txt", "meson.build", "binding.gyp", "configure.ac", "build.zig", "*.c", "*.cc", "*.cpp", "*.cxx", "*.h", "*.hpp", "*.m", "*.mm"],
    },
    Rule {
        key: "SUPPLY-CHAIN-AND-RELEASE",
        deps: &[],
        files: &[".github/workflows", ".gitlab-ci.yml", ".circleci", "Jenkinsfile", "azure-pipelines.yml", "bitbucket-pipelines.yml", "package.json", "Cargo.toml", "pyproject.toml", "requirements.txt", "go.mod", "Gemfile", "composer.json", "pom.xml", "build.gradle", "build.gradle.kts", "package-lock.json", "pnpm-lock.yaml", "yarn.lock", "Cargo.lock", "poetry.lock", "go.sum"],
    },
];

fn file_hit(path: &str, pattern: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    if let Some(ext) = pattern.strip_prefix("*.") {
        return base.to_lowercase().ends_with(&format!(".{}", ext.to_lowercase()));
    }
    if let Some(start) = pattern.strip_suffix('*') {
        return base.starts_with(start);
    }
    // A marker path, at the root or inside a scanned folder.
    path == pattern || path.ends_with(&format!("/{pattern}"))
}

/// The companions this project's stack calls for, in priority order, each with the evidence. Empty: only the core
/// attack classes apply.
pub fn detect(root: &Path) -> Vec<Pick> {
    let f = facts(root);
    let mut out = vec![];
    for r in RULES {
        let mut why: Vec<String> = vec![];
        let mut where_: BTreeSet<String> = BTreeSet::new();
        for (d, at) in &f.deps {
            if r.deps.iter().any(|x| matches(d, x)) && !why.contains(d) {
                why.push(d.clone());
                where_.insert(at.clone());
            }
        }
        let files: Vec<&String> = f.files.iter().filter(|p| r.files.iter().any(|x| file_hit(p, x))).collect();
        if why.is_empty() && files.is_empty() {
            continue;
        }
        let mut parts = vec![];
        if !why.is_empty() {
            let more = if why.len() > 3 { format!(" +{}", why.len() - 3) } else { String::new() };
            parts.push(format!("{}: {}{more}", where_.iter().next().cloned().unwrap_or_default(), why.iter().take(3).cloned().collect::<Vec<_>>().join(", ")));
        }
        if !files.is_empty() {
            let more = if files.len() > 3 { format!(" +{}", files.len() - 3) } else { String::new() };
            parts.push(format!("{}{more}", files.iter().take(3).map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
        }
        out.push(Pick { key: r.key, why: parts.join("; ") });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (p, c) in files {
            let f = d.path().join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, c).unwrap();
        }
        d
    }
    fn keys(d: &tempfile::TempDir) -> Vec<&'static str> {
        detect(d.path()).into_iter().map(|p| p.key).collect()
    }

    #[test]
    fn an_empty_folder_needs_only_the_core_classes() {
        assert!(keys(&project(&[("README.md", "# hi")])).is_empty());
    }

    #[test]
    fn a_tauri_app_with_an_llm_gateway_and_a_react_frontend() {
        // KOY IDE 2's own layout: a Rust gateway with a model client, a Tauri shell, a React frontend, CI.
        let d = project(&[
            ("package.json", r#"{"workspaces":["apps/*"],"devDependencies":{"@tauri-apps/cli":"^2"}}"#),
            ("apps/frontend/package.json", r#"{"dependencies":{"react":"^18","@modelcontextprotocol/sdk":"^1"}}"#),
            ("apps/desktop/src-tauri/tauri.conf.json", "{}"),
            ("crates/gateway/Cargo.toml", "[package]\nname = \"g\"\n\n[dependencies]\naxum = { version = \"0.8\" }\nlibc = \"0.2\"\nserde.workspace = true\n"),
            (".github/workflows/ci.yml", "on: push"),
        ]);
        let picks = detect(d.path());
        let k: Vec<&str> = picks.iter().map(|p| p.key).collect();
        assert_eq!(k, ["AI-AND-LLM", "DESKTOP-MOBILE-AND-LOCAL-IPC", "WEB-PROTOCOL-AND-AUTH", "CLIENT-SIDE", "MEMORY-SAFETY-AND-BINARY", "SUPPLY-CHAIN-AND-RELEASE"]);
        assert_eq!(picks[0].why, "apps/frontend/package.json: @modelcontextprotocol/sdk");
        assert!(picks[1].why.contains("@tauri-apps/cli") && picks[1].why.contains("apps/desktop/src-tauri/tauri.conf.json"), "{}", picks[1].why);
        assert_eq!(picks[2].why, "crates/gateway/Cargo.toml: axum");
    }

    #[test]
    fn infrastructure_databases_queues_and_python_services() {
        let d = project(&[
            ("Dockerfile", "FROM scratch"),
            ("infra/main.tf", "resource {}"),
            ("api/requirements.txt", "fastapi==0.110\nsqlalchemy>=2\ncelery\n"),
            ("worker/go.mod", "module x\nrequire github.com/nats-io/nats.go v1\n"),
        ]);
        assert_eq!(keys(&d), ["WEB-PROTOCOL-AND-AUTH", "DATA-ISOLATION-AND-LIFECYCLE", "PROTOCOLS-RPC-AND-MESSAGING", "CLOUD-AND-DEPLOYMENT", "SUPPLY-CHAIN-AND-RELEASE"]);
    }

    #[test]
    fn native_code_and_browser_extensions_by_their_files() {
        let d = project(&[("CMakeLists.txt", ""), ("src/parse.c", "int main(){}"), ("ext/manifest.json", r#"{"manifest_version": 3}"#)]);
        assert_eq!(keys(&d), ["CLIENT-SIDE", "MEMORY-SAFETY-AND-BINARY"]);
        // Any other manifest.json (a web app manifest) is not a browser extension.
        assert!(keys(&project(&[("public/manifest.json", r#"{"name": "x"}"#)])).is_empty());
    }

    #[test]
    fn model_code_without_an_sdk_by_its_file_names() {
        // KOY IDE 2's gateway talks to model APIs over HTTP: llm.rs and mcp.rs, no SDK in Cargo.toml.
        let d = project(&[("crates/gw/Cargo.toml", "[dependencies]\nreqwest = \"0.12\"\n"), ("crates/gw/src/llm.rs", ""), ("crates/gw/src/mcp.rs", "")]);
        let picks = detect(d.path());
        assert_eq!(picks[0], Pick { key: "AI-AND-LLM", why: "crates/gw/src/llm.rs, crates/gw/src/mcp.rs".into() });
        assert!(keys(&project(&[("src/llmore.js", ""), ("src/promptly.js", "")])).is_empty());
    }

    #[test]
    fn dependency_folders_are_never_read() {
        let d = project(&[("node_modules/openai/package.json", r#"{"dependencies":{"openai":"1"}}"#), ("target/x/Cargo.toml", "[dependencies]\ntauri = \"2\"\n")]);
        assert!(keys(&d).is_empty());
    }
}
